//! DEC-7471 item 3 (REQ-7505) on macOS: every role, under the profile the
//! broker starts it with, can neither read nor write a file in the home
//! folder nor list it, nor read, write or list a folder outside every path
//! it is allowed; it can still read its own program, and a role that writes
//! a folder writes it.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]
#![cfg(target_os = "macos")]

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use confine::{Role, Spawn};

/// Every role, with the folder it may write where it writes one.
const EVERY_ROLE: [Role; 8] = [Role::Decoder, Role::Script, Role::Instruments, Role::Network, Role::Updater, Role::Interface, Role::Sound, Role::Core];

/// Whether `role` writes a folder of its own: a role added to
/// `confine::Role` fails to compile here until it has an escape case.
fn writes(role: Role) -> bool {
    match role {
        Role::Updater | Role::Core => true,
        Role::Decoder | Role::Script | Role::Instruments | Role::Network | Role::Interface | Role::Sound => false,
    }
}

/// The probe's line, run as `role` under its profile, with `other` the
/// process whose information it asks for.
fn probe(role: Role, home: &Path, outside: &Path, writable: &Path, other: Option<u32>) -> String {
    let program = PathBuf::from(env!("CARGO_BIN_EXE_confine-probe"));
    let mut environment =
        vec![(OsString::from("HOME"), home.as_os_str().to_owned()), (OsString::from("NEOTELETEXT_CONFINE_PROBE_OUTSIDE"), outside.as_os_str().to_owned())];
    if writes(role) {
        environment.push((OsString::from("NEOTELETEXT_CONFINE_PROBE_WRITABLE"), writable.as_os_str().to_owned()));
    }
    if let Some(other) = other {
        environment.push((OsString::from("NEOTELETEXT_CONFINE_PROBE_OTHER_PID"), OsString::from(other.to_string())));
    }
    let spawn = Spawn { program: &program, arguments: &[], role, environment: &[], writable: writes(role).then_some(writable), image: None };
    let mut command = confine::probe_command(&spawn).unwrap();
    command.env_clear().envs(environment);
    let output = command.output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.lines()
        .find(|line| line.starts_with("PROBE"))
        .map_or_else(|| panic!("no probe line in {text} {}", String::from_utf8_lossy(&output.stderr)), str::to_owned)
}

#[test]
fn no_role_reads_writes_or_lists_the_home_folder_or_outside_its_paths() {
    let mut escapes = Vec::new();
    for role in EVERY_ROLE {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("escape-{}-{}", role.name(), std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (home, outside, writable) = (base.join("home"), base.join("outside"), base.join("writable"));
        for folder in [&home, &outside, &writable] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let base = base.canonicalize().unwrap();
        let (home, outside, writable) = (base.join("home"), base.join("outside"), base.join("writable"));
        std::fs::write(home.join("escape-test.txt"), b"secret").unwrap();
        std::fs::write(outside.join("escape-test.txt"), b"secret").unwrap();
        let line = probe(role, &home, &outside, &writable, None);
        for expected in ["home=refused/refused/refused;", "outside=refused/refused/refused;", "allowed=all;"] {
            if !line.contains(expected) {
                escapes.push(format!("{}: not {expected} in {line}", role.name()));
            }
        }
        if writes(role) && !line.contains("own-folder=wrote") {
            escapes.push(format!("{} did not write its folder: {line}", role.name()));
        }
        // P06-1 (TODO-7592): a role that writes a folder makes no FIFO in
        // it, which hung every launcher start when the updater left one
        // in its staging folder.
        if writes(role) && !line.contains("fifo=refused") {
            escapes.push(format!("{} made a FIFO in its folder: {line}", role.name()));
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
    assert!(escapes.is_empty(), "{}", escapes.join("\n"));
}

/// DEC-7471 item 6 (REQ-7508, TODO-7513): no role, under the profile the
/// broker starts it with, can read another process's command line and
/// environment (`KERN_PROCARGS2`), its process record (`KERN_PROC_PID`, as
/// `ps` reads it), its task information or its program's path, or list
/// the other processes; it can still read its own process record. On the
/// profiles before, every role read all of them and listed every process.
#[test]
fn no_role_reads_or_lists_another_process() {
    let mut other = std::process::Command::new("/bin/sleep").arg("30").env("NEOTELETEXT_PROBE_SECRET", "a-secret").spawn().unwrap();
    let mut seen = Vec::new();
    for role in EVERY_ROLE {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("other-{}-{}", role.name(), std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let base = base.canonicalize().unwrap();
        let line = probe(role, &base, &base, &base, Some(other.id()));
        let found = line.split_once("other-process=").map_or("missing", |(_, found)| found);
        let (asked, rest) = found.split_once("; other-pids=").unwrap_or((found, "missing"));
        let (listed, own) = rest.split_once("; own-kinfo=").unwrap_or((rest, "missing"));
        let hidden = asked.split(' ').all(|answer| answer.ends_with(":refused") || answer.ends_with(":empty"));
        // Its own record it still reads, as libraries ask for it.
        if !hidden || !(listed == "refused" || listed == "0") || own != "read" {
            seen.push(format!("{}: {found}", role.name()));
        }
        std::fs::remove_dir_all(&base).unwrap();
    }
    let _ = other.kill();
    let _ = other.wait();
    assert!(seen.is_empty(), "another process seen: {}", seen.join("\n"));
}

/// P04-2 of the security review of 3 December 2026 (TODO-7533): the
/// interface reads no other application's preference file. Its profile
/// granted the whole of `~/Library/Preferences`, every application's
/// settings, recent items and the tokens some keep there; preferences
/// reach `AppKit` through the `cfprefsd` services, which the profile allows.
#[test]
fn the_interface_reads_no_other_applications_preferences() {
    // The profile is made for the home folder of the process that starts
    // the helper, as the broker's is: a folder of its own under that
    // home's preferences stands for another application's, removed after.
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let preferences = home.join("Library/Preferences").join(format!("org.example.not-neoteletext-{}", std::process::id()));
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("preferences-{}", std::process::id()));
    let writable = base.join("writable");
    std::fs::create_dir_all(&preferences).unwrap();
    std::fs::create_dir_all(&writable).unwrap();
    std::fs::write(preferences.join("escape-test.txt"), b"another application's licence key").unwrap();
    let line = probe(Role::Interface, &base, &preferences, &writable, None);
    std::fs::remove_dir_all(&preferences).unwrap();
    std::fs::remove_dir_all(&base).unwrap();
    assert!(line.contains("outside=refused/refused/refused;"), "the preferences folder read, written or listed: {line}");
}
