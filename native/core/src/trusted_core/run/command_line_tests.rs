//! Tests of the browser's command line.
#![allow(clippy::unwrap_used, reason = "a test")]

use super::*;

fn parse(given: &[&str]) -> Result<CommandLine, String> {
    arguments(given.iter().map(|argument| String::from(*argument)))
}

/// Decision 113: `--no-keychain` anywhere on the command line is a flag,
/// never an address; without it the secret store is used as before.
#[test]
fn no_keychain_is_a_flag_anywhere_on_the_command_line() {
    let plain = parse(&["https://news.example/teletext/"]).unwrap();
    assert_eq!(plain.no_keychain, !KEYCHAIN_BY_DEFAULT);
    let first = parse(&[NO_KEYCHAIN, "--allow-local-ips=192.168.0.166", "http://192.168.0.166:8098/kitchensink/"]).unwrap();
    assert_eq!(
        first,
        CommandLine {
            addresses: vec![String::from("http://192.168.0.166:8098/kitchensink/")],
            allow_local: Some(LocalAccess::parse(["192.168.0.166"]).unwrap()),
            no_keychain: true,
            input_trace: false,
        }
    );
    let last = parse(&["https://news.example/teletext/", NO_KEYCHAIN]).unwrap();
    assert!(last.no_keychain);
    assert_eq!(last.addresses, vec![String::from("https://news.example/teletext/")]);
}

/// The owner, 28 October 2026: on macOS the Keychain is off unless
/// `--keychain` is given, until NeoTeletext is signed with its Developer
/// ID; `--keychain` turns it on anywhere on the command line, and
/// `--no-keychain` after it off again.
#[test]
fn the_keychain_is_off_by_default_on_macos_and_keychain_turns_it_on() {
    assert_eq!(KEYCHAIN_BY_DEFAULT, !cfg!(target_os = "macos"));
    assert!(!parse(&[KEYCHAIN, "https://news.example/teletext/"]).unwrap().no_keychain);
    assert!(parse(&[KEYCHAIN, NO_KEYCHAIN]).unwrap().no_keychain);
}

/// DEC-7466 item 2: `--allow-local-ips=LIST`, in one place: its uses add
/// up, `all` among them is all, and without it there is no local access.
/// The switch it replaced, the flag without its list and a list with an
/// item of no form allowed stop the browser, with a message that names the
/// forms; none is ever taken as an address to open.
#[test]
fn the_local_access_flag_is_read_once_and_refused_whole_when_wrong() {
    assert_eq!(parse(&["https://news.example/"]).unwrap().allow_local, None);
    let added = parse(&["--allow-local-ips=localhost", "https://news.example/", "--allow-local-ips=192.168.1.0/24,fd00::5"]).unwrap();
    assert_eq!(added.allow_local, Some(LocalAccess::parse(["localhost", "192.168.1.0/24,fd00::5"]).unwrap()));
    assert_eq!(added.addresses, ["https://news.example/"]);
    assert_eq!(parse(&["--allow-local-ips=10.0.0.1,all"]).unwrap().allow_local, Some(LocalAccess::parse(["all"]).unwrap()));
    for wrong in [
        &["--allow-local", "192.168.0.166"][..],
        &["--allow-local"],
        &["--allow-local-ips"],
        &["--allow-local-ips", "all"],
        &["--allow-local-ips="],
        &["--allow-local-ips=nas.lan"],
        &["--allow-local-ips=192.168.1.10:8080"],
        &["--allow-local-ips=192.168.1.5/24"],
        &["--allow-local-ips=8.8.8.8"],
        &["--allow-local-ips=10.0.0.1,,10.0.0.2"],
    ] {
        let error = parse(wrong).unwrap_err();
        assert!(error.contains("--allow-local-ips"), "{wrong:?}: {error}");
    }
    assert!(parse(&["--allow-local-ips=192.168.1.5/24"]).unwrap_err().contains("192.168.1.0/24"), "the network address it should be");
}

/// The owner, 27 October 2026: `--input-trace` is a flag anywhere on the
/// command line, never an address.
#[test]
fn input_trace_is_a_flag() {
    assert!(!parse(&["https://news.example/teletext/"]).unwrap().input_trace);
    let traced = parse(&["https://news.example/teletext/", INPUT_TRACE, NO_KEYCHAIN]).unwrap();
    assert!(traced.input_trace && traced.no_keychain);
    assert_eq!(traced.addresses, vec![String::from("https://news.example/teletext/")]);
}
