//! The two halves of confinement: [`spawn`], the parent's side, which
//! starts a helper confined, and [`apply`], a process's own side.

use std::ffi::OsString;
use std::io;
use std::path::Path;

#[cfg(unix)]
use crate::unix as platform;
#[cfg(windows)]
use crate::windows as platform;
use crate::{Process, Report, Role};

/// How the trusted core starts a helper.
#[derive(Debug)]
pub struct Spawn<'a> {
    /// The helper's program, beside the trusted core's.
    pub program: &'a Path,
    /// Its arguments.
    pub arguments: &'a [OsString],
    /// What it is for.
    pub role: Role,
    /// The whole of its environment: nothing the trusted core has is
    /// passed on unasked.
    pub environment: &'a [(OsString, OsString)],
    /// The one folder it may write: the trusted core's settings.
    pub writable: Option<&'a Path>,
    /// A sealed image it is given, on Linux: a script host's snapshot
    /// after the prelude (TODO-7704). Never with a role that has a channel
    /// to the broker or a connector.
    pub image: Option<&'a crate::SharedImage>,
}

/// Confines the calling process as `role` says, where a process confines
/// itself: Linux. Elsewhere the broker confined it at its start, and this
/// says so. `writable` is the one folder it may write (the core's
/// settings). Called first thing, before any thread exists: a filter
/// applies to the thread that sets it and those it then starts.
///
/// # Errors
/// When any layer cannot be applied, or the platform has no sandbox; the
/// process then ends, and its parent reports it (decision 58).
pub fn apply(role: Role, writable: Option<&Path>) -> Result<Report, String> {
    #[cfg(target_os = "linux")]
    {
        crate::linux::apply(role, writable)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = writable;
        Ok(crate::macos::apply(role))
    }
    #[cfg(windows)]
    {
        let _ = (role, writable);
        Ok(crate::windows::apply())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        let _ = (role, writable);
        Err(String::from("this platform has no sandbox for the browser, so nothing is run on it"))
    }
}

/// Starts a helper, confined as its role says, with its pipes; standard
/// error is a pipe its parent relays to its own, on every desktop, so no
/// helper holds the console or terminal the browser was started from
/// (decision 100 item 1; TODO-7597 section 1).
///
/// # Errors
/// When the helper cannot be started, confined.
pub fn spawn(spawn: &Spawn<'_>) -> io::Result<Process> {
    platform::spawn(spawn)
}

/// Starts `command`, a program of the browser's own that runs beside the
/// broker unconfined (the file chooser), so that it inherits nothing of a
/// helper's. On Windows the standard library's start inherits every
/// inheritable handle of the broker, so it waits until no confined start
/// has a helper's pipe ends inheritable (security review of 3 December
/// 2026, finding P07-2; TODO-7600 section 4). Elsewhere it is the
/// standard library's start.
///
/// # Errors
/// When the program cannot be started.
pub fn start_beside_helpers(command: &mut std::process::Command) -> io::Result<std::process::Child> {
    #[cfg(windows)]
    {
        crate::windows::start_beside_helpers(command)
    }
    #[cfg(not(windows))]
    {
        command.spawn()
    }
}

#[cfg(test)]
mod tests;
