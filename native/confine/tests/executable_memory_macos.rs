//! DEC-7699 item 1 on macOS (TODO-7703): a script host, signed as the
//! release signs every program (the hardened runtime, no entitlement;
//! `scripts/release/sign-macos.sh`) and started under the script role's
//! profile, can run no code it made itself. The hardened runtime refuses
//! it when the page first runs, not when the page is made executable
//! (measured by work package 0, TODO-7700), so the test runs a page and
//! expects the process killed. A control signed with
//! `com.apple.security.cs.allow-unsigned-executable-memory`, the
//! entitlement a script host that compiled at run time would need, runs
//! the same page, so the test is shown to tell the two apart.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]
#![cfg(target_os = "macos")]

use std::ffi::OsString;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use confine::{Role, Spawn};

/// The signal the kernel kills a process with whose code signature an
/// executed page breaks (`SIGKILL`; the crash report says "Code Signature
/// Invalid").
const KILLED_BY_CODE_SIGNING: i32 = libc::SIGKILL;

/// The control's entitlements: unsigned executable memory allowed, the
/// weakest of the hardened runtime's code entitlements.
const UNSIGNED_EXECUTABLE_MEMORY: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>com.apple.security.cs.allow-unsigned-executable-memory</key><true/></dict></plist>
"#;

/// A copy of the probe program in a folder of its own named `name`, signed
/// ad hoc with the hardened runtime, as the release signs it with its
/// identity, and with `entitlements` when given.
fn signed(name: &str, entitlements: Option<&str>) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("executable-memory-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    let program = folder.join("confine-probe");
    std::fs::copy(env!("CARGO_BIN_EXE_confine-probe"), &program).unwrap();
    let mut command = Command::new("/usr/bin/codesign");
    command.args(["--force", "--options", "runtime", "--timestamp=none", "--sign", "-"]);
    if let Some(entitlements) = entitlements {
        let file = folder.join("entitlements.plist");
        std::fs::write(&file, entitlements).unwrap();
        command.arg("--entitlements").arg(file);
    }
    let output = command.arg(&program).output().unwrap();
    assert!(output.status.success(), "codesign: {}", String::from_utf8_lossy(&output.stderr));
    program
}

/// `program` run as the broker starts a script host, under the script
/// role's profile, trying `probe`.
fn run(program: &Path, probe: &str) -> Output {
    let spawn = Spawn { program, arguments: &[], role: Role::Script, environment: &[], writable: None, image: None };
    let mut command = confine::probe_command(&spawn).unwrap();
    command.env_clear().env("NEOTELETEXT_CONFINE_PROBE", OsString::from(probe));
    command.output().unwrap()
}

/// The probe's one line.
fn probe_line(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.lines()
        .find(|line| line.starts_with("PROBE"))
        .map_or_else(|| panic!("no probe line in {text:?} ({}; {})", output.status, String::from_utf8_lossy(&output.stderr)), str::to_owned)
}

/// The signed script host: a page it made executable never runs, since
/// the kernel kills it at the page; `MAP_JIT` is refused; and its own
/// signed code cannot be made writable. On the control the page runs and
/// `MAP_JIT` is allowed, so the test tells a process that may run code it
/// made from one that may not. Making an unsigned page executable
/// succeeds in both: the hardened runtime's refusal comes at execution.
#[test]
fn a_signed_script_host_runs_no_code_it_made() {
    let release = signed("release", None);
    let output = run(&release, "run-page");
    assert_eq!(output.status.signal(), Some(KILLED_BY_CODE_SIGNING), "the page ran: {output:?}");
    let refused = probe_line(&run(&release, "executable-memory"));
    assert!(refused.starts_with("PROBE map-jit=refused") && refused.contains("own-code=refused"), "{refused}");
    assert!(refused.contains("unsigned-executable=allowed"), "the refusal moved to the call: {refused}");

    let control = signed("control", Some(UNSIGNED_EXECUTABLE_MEMORY));
    let output = run(&control, "run-page");
    assert!(output.status.success(), "the control was stopped: {output:?}");
    assert_eq!(probe_line(&output), "PROBE run-page=allowed");
    let allowed = probe_line(&run(&control, "executable-memory"));
    assert!(allowed.starts_with("PROBE map-jit=allowed"), "{allowed}");
}
