//! DEC-7604 items 1 and 2 (the security review of 3 December 2026, finding
//! P03-3, TODO-7593): started where no Wayland display answers, as in an
//! X11 session, the browser starts nothing, says on standard error that
//! X11 is not supported, and ends in failure.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test")]
#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]

use std::io::Read as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// A ceiling on the broker's refusal, which takes milliseconds: it looks
/// for one socket and, finding no session bus either, shows no
/// notification. A browser still running at the ceiling is ended, and the
/// test fails.
const REFUSES_WITHIN: Duration = Duration::from_secs(30);
/// How often the broker's end is looked for.
const LOOK_EVERY: Duration = Duration::from_millis(20);
/// An X display that names no server: the session is an X11 one by its
/// environment, and code that still followed `DISPLAY` opens no window on
/// the screen of whoever runs this test.
const NO_X_SERVER: &str = ":947";

#[test]
fn without_a_wayland_display_the_browser_does_not_start_and_says_x11_is_not_supported() {
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("x11-not-supported-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let (home, runtime) = (scratch.join("home"), scratch.join("runtime"));
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&runtime).unwrap();
    // Only this environment: no `WAYLAND_DISPLAY`, an empty runtime folder
    // (so no Wayland socket and no session bus, and the real desktop is
    // shown nothing), and an X display.
    let mut browser = Command::new(env!("CARGO_BIN_EXE_neoteletext"))
        .env_clear()
        .env("HOME", &home)
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("DISPLAY", NO_X_SERVER)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut errors = browser.stderr.take().unwrap();
    let said = std::thread::spawn(move || {
        let mut said = String::new();
        let _ = errors.read_to_string(&mut said);
        said
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = browser.try_wait().unwrap() {
            break Some(status);
        }
        if started.elapsed() >= REFUSES_WITHIN {
            let _ = browser.kill();
            let _ = browser.wait();
            break None;
        }
        std::thread::sleep(LOOK_EVERY);
    };
    let status = status.expect("the browser was still running without a Wayland display");
    let said = said.join().unwrap();
    assert!(!status.success(), "ended in failure: {status}; it said: {said}");
    assert!(
        said.contains(
            "NeoTeletext does not support X11. To keep you as secure as possible it runs only in a Wayland session. Log in to a Wayland session (for example \
             GNOME or KDE Plasma on Wayland) and start NeoTeletext again."
        ),
        "it said: {said}"
    );
    assert!(!said.contains("started confined"), "nothing was started; it said: {said}");
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0, "nothing was made in the user's folder");
    std::fs::remove_dir_all(&scratch).unwrap();
}
