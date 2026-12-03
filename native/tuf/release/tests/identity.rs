//! The release tool's `check` and the identity every program of a version
//! was built with (the security review of 3 December 2026, finding P14-2,
//! TODO-7602): the launcher, the broker and the updater each have the
//! release identity built in, so each carries its identity mark, and a
//! version whose programs disagree is refused. Before, the mark was read
//! from the launcher alone, and a production launcher beside an updater
//! that trusts the test keys passed.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test")]

use std::path::{Path, PathBuf};
use std::process::Command;

use update::platform::{LAUNCHER_PROGRAM, MARKED_PROGRAM, Platform};

/// The updater's program in a version.
const UPDATER_PROGRAM: &str = "neoteletext-updater";
/// What the tool says of programs built with different identities.
const DIFFERENT: &str = "different identities";

/// The test's folder, empty.
fn scratch(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("identity-{name}"));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// A stand-in for `program` in `folder`, carrying the mark of `identity`.
fn write_program(folder: &Path, platform: Platform, program: &str, identity: &str) {
    let file = folder.join(platform.program_path(program));
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, format!("{program} \u{1}neoteletext-identity\u{1}{identity}\u{1} and the rest of it")).unwrap();
}

/// What `neoteletext-release check` says on standard error of a version
/// whose three marked programs were built with these identities; the
/// check never succeeds here, since no stand-in version is signed.
fn check_says(name: &str, launcher: &str, broker: &str, updater: &str) -> String {
    let folder = scratch(name);
    let platform = Platform::this().unwrap();
    write_program(&folder, platform, LAUNCHER_PROGRAM, launcher);
    write_program(&folder, platform, MARKED_PROGRAM, broker);
    write_program(&folder, platform, UPDATER_PROGRAM, updater);
    let output = Command::new(env!("CARGO_BIN_EXE_neoteletext-release")).args(["check", folder.to_str().unwrap(), platform.name()]).output().unwrap();
    assert!(!output.status.success(), "an unsigned stand-in version passed the check");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Finding P14-2: a production launcher beside an updater built with a
/// test identity, which trusts the test keys' update host and root, is
/// refused by name.
#[test]
fn a_production_launcher_with_a_test_updater_is_refused() {
    let said = check_says("test-updater", "production", "production", "test");
    assert!(said.contains(DIFFERENT) && said.contains(UPDATER_PROGRAM), "{said}");
}

/// The same for the broker and trusted core, which have the update host
/// and whether updates are keyed built in.
#[test]
fn a_production_launcher_with_a_test_broker_is_refused() {
    let said = check_says("test-broker", "production", "test", "production");
    assert!(said.contains(DIFFERENT) && said.contains(MARKED_PROGRAM), "{said}");
}

/// A version whose programs agree is not refused for its identity: it
/// goes on to the launcher's own acceptance check, which this unsigned
/// stand-in fails for another reason.
#[test]
fn programs_of_one_identity_are_not_refused_for_it() {
    let said = check_says("agreeing", "production", "production", "production");
    assert!(!said.contains(DIFFERENT) && !said.contains("identity mark"), "{said}");
}

/// A program that has the identity built in and carries no mark is
/// refused: nothing says what it trusts.
#[test]
fn a_marked_program_without_its_mark_is_refused() {
    let folder = scratch("no-mark");
    let platform = Platform::this().unwrap();
    write_program(&folder, platform, LAUNCHER_PROGRAM, "production");
    write_program(&folder, platform, MARKED_PROGRAM, "production");
    let updater = folder.join(platform.program_path(UPDATER_PROGRAM));
    std::fs::write(&updater, "an updater with no mark").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_neoteletext-release")).args(["check", folder.to_str().unwrap(), platform.name()]).output().unwrap();
    assert!(!output.status.success(), "an updater with no identity mark passed the check");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("no identity mark") && said.contains(UPDATER_PROGRAM), "{said}");
}
