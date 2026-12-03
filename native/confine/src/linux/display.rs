//! The Wayland display, the only display the Linux browser uses
//! (DEC-7604): X11 is not supported, because an X client holding the
//! user's X authority can type into and read every other X client, which
//! no confinement of the interface can stop (the security review of 3
//! December 2026, finding P03-3). The broker looks for the display here
//! before it starts anything, and the interface's private runtime folder
//! (`runtime`) has the same socket mounted back, so the two cannot
//! disagree about where it is. The launcher looks first of all, before it
//! chooses a version, so a session that cannot run the browser counts no
//! trial's start: it never rolls an update back to a version that still
//! ran under X11.

use std::ffi::OsStr;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

/// The Wayland display when `WAYLAND_DISPLAY` is not set, as
/// `wl_display_connect` defaults to it (libwayland's `wayland-client.c`).
pub const WAYLAND_DEFAULT: &str = "wayland-0";
/// What the person is told when there is no Wayland display, on standard
/// error and on the desktop (DEC-7604 item 2, in the owner's sense: X11
/// is not supported, to ensure maximum security).
pub const X11_NOT_SUPPORTED: &str = "NeoTeletext does not support X11. To keep you as secure as possible it runs only in a Wayland session. Log in to a \
                                     Wayland session (for example GNOME or KDE Plasma on Wayland) and start NeoTeletext again.";
/// The heading of the desktop's notification of [`X11_NOT_SUPPORTED`].
pub const X11_NOT_SUPPORTED_HEADING: &str = "NeoTeletext does not support X11";
/// The application the notification names.
pub const APPLICATION: &str = "NeoTeletext";
/// The name of the menu entry, and of its icon, that the launcher installs
/// (`launcher`'s `unix/linux.rs`, `neoteletext.desktop`), by which the
/// desktop shows the notification as the browser's.
pub const DESKTOP_ENTRY: &str = "neoteletext";
/// The variable that names the Wayland display (`wl_display_connect`).
const WAYLAND_DISPLAY: &str = "WAYLAND_DISPLAY";
/// The variable that names the user's runtime folder (the XDG Base
/// Directory Specification), where a display named without a folder is.
const RUNTIME_FOLDER: &str = "XDG_RUNTIME_DIR";

/// Where the Wayland display's socket is, by `wl_display_connect`'s rule
/// (libwayland's `wayland-client.c`, `connect_to_socket`): `display` is
/// `WAYLAND_DISPLAY`'s value, [`WAYLAND_DEFAULT`] when it is not set or
/// empty; an absolute name is the socket's path, and any other is in
/// `runtime`, `XDG_RUNTIME_DIR`'s value, without which there is none.
#[must_use]
pub fn wayland_path(display: Option<&OsStr>, runtime: Option<&Path>) -> Option<PathBuf> {
    let name = display.filter(|name| !name.is_empty()).map_or_else(|| PathBuf::from(WAYLAND_DEFAULT), PathBuf::from);
    if name.is_absolute() {
        return Some(name);
    }
    runtime.filter(|runtime| runtime.is_absolute()).map(|runtime| runtime.join(name))
}

/// The Wayland display's socket for `display` and `runtime`
/// ([`wayland_path`]), when a compositor answers there. It is connected to
/// and the connection closed at once, with nothing sent: a name alone, or
/// a socket file a compositor that has ended left behind, is no display,
/// and the browser would start its helpers only for the interface to fail.
#[must_use]
pub fn wayland_socket_at(display: Option<&OsStr>, runtime: Option<&Path>) -> Option<PathBuf> {
    wayland_path(display, runtime).filter(|path| answers(path))
}

/// Whether a local socket at `path` takes a connection.
fn answers(path: &Path) -> bool {
    UnixStream::connect(path).is_ok()
}

/// Where the Wayland display's socket is by this process's environment
/// ([`wayland_path`]), answering or not.
pub(super) fn wayland_path_here() -> Option<PathBuf> {
    let display = std::env::var_os(WAYLAND_DISPLAY);
    let runtime = std::env::var_os(RUNTIME_FOLDER).map(PathBuf::from);
    wayland_path(display.as_deref(), runtime.as_deref())
}

/// The Wayland display's socket by this process's environment, when a
/// compositor answers there ([`wayland_socket_at`]); none on an X11
/// session, on a console and over a remote shell, where the browser does
/// not start (DEC-7604 item 1).
#[must_use]
pub fn wayland_socket() -> Option<PathBuf> {
    wayland_path_here().filter(|path| answers(path))
}

/// Nothing when a Wayland display answers ([`wayland_socket`]). Otherwise
/// `tell_desktop` is given [`X11_NOT_SUPPORTED_HEADING`] and
/// [`X11_NOT_SUPPORTED`] to show on the desktop, since a person who starts
/// the browser from a menu never sees standard error, and nothing is
/// started (DEC-7604 items 1 and 2).
///
/// # Errors
///
/// [`X11_NOT_SUPPORTED`], for the caller to write on standard error before
/// it ends in failure.
pub fn require_wayland(tell_desktop: impl FnOnce(&str, &str)) -> Result<(), String> {
    if wayland_socket().is_some() {
        return Ok(());
    }
    tell_desktop(X11_NOT_SUPPORTED_HEADING, X11_NOT_SUPPORTED);
    Err(X11_NOT_SUPPORTED.to_owned())
}
