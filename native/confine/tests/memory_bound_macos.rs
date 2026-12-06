//! DEC-7828 and TODO-7827 items 1 to 3 on macOS: a script host, a decoder
//! and a web client start confined, and the process that started them
//! holds each to its role's memory bound from outside. macOS 15.6 refuses
//! the limit a helper set on itself before (`RLIMIT_DATA` and `RLIMIT_AS`
//! below the process's virtual size), so on the code before this a probe
//! confining itself as any of the three said "cannot limit its memory:
//! Invalid argument" and ended, and nothing bounded it.
//!
//! Each probe is started as the broker starts a helper ([`confine::spawn`],
//! under its role's profile), confines itself as the helper does, and then
//! writes fresh memory as fast as it can; it must be ended by its parent
//! near its bound, and say so in how it ended.

#![cfg(target_os = "macos")]

use std::ffi::OsString;
use std::io::{BufRead as _, BufReader};
use std::os::unix::process::ExitStatusExt as _;
use std::path::Path;

use confine::{
    DECODER_MEMORY_BYTES, DECODER_PICTURE_MEMORY_BYTES, PICTURE_ARGUMENT, Role, SCRIPT_MEMORY_BYTES, Spawn, WEB_CLIENT_ARGUMENT, WEB_CLIENT_MEMORY_BYTES,
};

/// How far past its bound a helper writing memory as fast as it can may
/// get before it is ended. Its parent reads every millisecond; on the Mac
/// (macOS 15.6, Apple M1, 6 December 2026) a child writing about 128 MiB
/// in 20 ms was ended at 128 to 136 MiB against a bound of 128 MiB, so
/// 8 MiB a reading quiet. The margin is eight readings' growth, for a
/// machine busy with other work, whose watch thread waits longer for a
/// processor.
const OVERSHOOT_BYTES: u64 = 64 * 1024 * 1024;

/// The report's layer for a bound held by the parent.
const BOUND_LAYER: &str = "memory bound, held by its parent";

/// Bytes in a mebibyte, for what is printed.
const MEBIBYTE: u64 = 1024 * 1024;

/// Starts a probe confined as `role` with `arguments`, which confines
/// itself as `name` and writes memory without end, and requires that its
/// parent ends it between `bound` and the overshoot past it.
fn is_held_to(role: Role, name: &str, arguments: &[&str], bound: usize) {
    let bound = u64::try_from(bound).unwrap();
    let program = Path::new(env!("CARGO_BIN_EXE_confine-probe"));
    let arguments: Vec<OsString> = arguments.iter().map(OsString::from).collect();
    let environment = [
        (OsString::from("NEOTELETEXT_CONFINE_PROBE"), OsString::from("grow-memory")),
        (OsString::from("NEOTELETEXT_CONFINE_PROBE_ROLE"), OsString::from(name)),
    ];
    let mut process = confine::spawn(&Spawn { program, arguments: &arguments, role, environment: &environment, writable: None, image: None }).unwrap();
    assert!(process.report.layers.iter().any(|layer| layer == BOUND_LAYER), "{name}: {}", process.report);
    let said: Vec<String> = BufReader::new(process.stdout.take().unwrap()).lines().map(Result::unwrap).collect();
    let status = process.wait().unwrap();
    assert!(said.first().is_some_and(|line| line.starts_with("PROBE confined=") && line.contains(BOUND_LAYER)), "{name} {arguments:?}: {said:?}");
    let stop = process.memory_stop().unwrap_or_else(|| panic!("{name} {arguments:?} was not ended for its memory: {status}, {said:?}"));
    assert_eq!(status.signal(), Some(libc::SIGKILL), "{name}: {status}");
    assert_eq!(stop.bound, bound, "{name}");
    assert!(stop.held > bound && stop.held <= bound + OVERSHOOT_BYTES, "{name} {arguments:?}: ended at {} bytes, bound {bound}", stop.held);
    println!("{name} {arguments:?}: ended at {} MiB against its bound of {} MiB", stop.held.div_ceil(MEBIBYTE), bound / MEBIBYTE);
}

/// TODO-7827 item 1: the script host.
#[test]
fn a_script_host_writing_memory_without_end_is_ended_at_its_bound() {
    is_held_to(Role::Script, "script", &[], SCRIPT_MEMORY_BYTES);
}

/// TODO-7827 item 2: a decoder, in both its modes, and the fetcher
/// program started as a web client.
#[test]
fn a_decoder_and_a_web_client_writing_memory_without_end_are_ended_at_their_bounds() {
    is_held_to(Role::Decoder, "decoder", &[], DECODER_MEMORY_BYTES);
    is_held_to(Role::Decoder, "decoder", &[PICTURE_ARGUMENT], DECODER_PICTURE_MEMORY_BYTES);
    is_held_to(Role::Network, "network", &[WEB_CLIENT_ARGUMENT], WEB_CLIENT_MEMORY_BYTES);
}
