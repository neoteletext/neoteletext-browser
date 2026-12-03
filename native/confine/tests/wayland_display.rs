//! DEC-7604 item 1 (the security review of 3 December 2026, finding P03-3,
//! TODO-7593): the Linux browser runs only where a Wayland display
//! answers. These are the rules the broker looks by before it starts
//! anything, and by which the interface's private runtime folder gets the
//! same socket.

#![cfg(target_os = "linux")]
#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]
#![allow(clippy::unwrap_used, reason = "a test")]

use std::ffi::OsStr;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};

use confine::display::{WAYLAND_DEFAULT, wayland_path, wayland_socket_at};

/// A new empty folder for one test, as a session's runtime folder: in the
/// temporary folder the environment names (`TMPDIR`), never the build
/// folder, whose path can be too long for a socket's (`sun_path`, 108
/// bytes in `unix(7)`).
fn runtime_folder(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("nt-wd-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// `wl_display_connect`'s rule: the default name, a name in the runtime
/// folder, an absolute path as it is, and nothing without a runtime folder.
#[test]
fn the_display_is_where_libwayland_looks_for_it() {
    let runtime = Path::new("/run/user/1000");
    assert_eq!(WAYLAND_DEFAULT, "wayland-0");
    assert_eq!(wayland_path(None, Some(runtime)), Some(runtime.join("wayland-0")));
    assert_eq!(wayland_path(Some(OsStr::new("")), Some(runtime)), Some(runtime.join("wayland-0")), "an empty name is no name");
    assert_eq!(wayland_path(Some(OsStr::new("wayland-7")), Some(runtime)), Some(runtime.join("wayland-7")));
    assert_eq!(wayland_path(Some(OsStr::new("/somewhere/display")), None), Some(PathBuf::from("/somewhere/display")));
    assert_eq!(wayland_path(Some(OsStr::new("wayland-7")), None), None, "a name with no runtime folder to be in");
    assert_eq!(wayland_path(None, Some(Path::new("run/user/1000"))), None, "a runtime folder that is no absolute path");
}

/// An X11 session, a console and a remote shell: the runtime folder holds
/// no Wayland socket, so there is no display, whatever `DISPLAY` says.
#[test]
fn a_session_without_a_wayland_socket_has_no_display() {
    let runtime = runtime_folder("none");
    assert_eq!(wayland_socket_at(None, Some(&runtime)), None);
    assert_eq!(wayland_socket_at(Some(OsStr::new("wayland-1")), Some(&runtime)), None, "a name alone is no display");
    assert_eq!(wayland_socket_at(None, None), None);
    std::fs::remove_dir_all(&runtime).unwrap();
}

/// A compositor listening is a display, at the default name and at a
/// given one; the socket file it leaves behind when it ends is not.
#[test]
fn a_display_is_a_socket_that_answers() {
    let runtime = runtime_folder("answers");
    let default = runtime.join(WAYLAND_DEFAULT);
    let compositor = UnixListener::bind(&default).unwrap();
    assert_eq!(wayland_socket_at(None, Some(&runtime)), Some(default.clone()));
    assert_eq!(wayland_socket_at(Some(OsStr::new("wayland-1")), Some(&runtime)), None, "another display's name");
    drop(compositor);
    assert!(default.exists(), "the socket file is left behind");
    assert_eq!(wayland_socket_at(None, Some(&runtime)), None, "nothing answers at a socket left behind");
    let named = runtime.join("wayland-1");
    let _compositor = UnixListener::bind(&named).unwrap();
    assert_eq!(wayland_socket_at(Some(OsStr::new("wayland-1")), Some(&runtime)), Some(named.clone()));
    assert_eq!(wayland_socket_at(Some(named.as_os_str()), None), Some(named), "an absolute name needs no runtime folder");
    std::fs::remove_dir_all(&runtime).unwrap();
}
