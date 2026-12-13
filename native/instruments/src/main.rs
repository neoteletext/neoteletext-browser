//! The sound helper's instrument process (DEC-7605): it parses and renders
//! a page's local sounds and answers the sound helper, its only peer, with
//! blocks of samples. It holds no sound socket, no file and no network:
//! confined as a decoder is, before anything is read.
//!
//! A malformed message from the sound helper ends it.

// On Windows, a desktop program: no console window opens with it.
#![cfg_attr(windows, windows_subsystem = "windows")]
// No panicking constructs: this program reads input from outside the
// process. The same list is in each such crate; scripts/check.sh checks
// that they agree.
#![deny(
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]

use std::fs::File;
use std::io;
#[cfg(unix)]
use std::os::fd::AsFd as _;
#[cfg(windows)]
use std::os::windows::io::AsHandle as _;
use std::process::ExitCode;

fn main() -> ExitCode {
    // First, before any thread: a decoder's confinement and nothing more.
    match confine::apply(confine::Role::Instruments, None) {
        Ok(report) => eprintln!("neoteletext-instruments: confined: {report}"),
        Err(error) => {
            eprintln!("neoteletext-instruments: {error}");
            return ExitCode::FAILURE;
        }
    }
    // Standard output unbuffered, so each answer goes in one write
    // (`instruments::serve`): the standard library's is line-buffered.
    // Its one thread renders, once a device buffer: given real-time
    // precedence here where a confined process may give it to itself, and
    // by the broker on Linux (DEC-8106). Refused, it still renders.
    #[cfg(any(target_os = "macos", windows))]
    match confine::raise_render_thread(protocol::instruments::RENDER_PERIOD) {
        Ok(given) => eprintln!("neoteletext-instruments: the render thread runs as {given}"),
        Err(error) => eprintln!(
            "neoteletext-instruments: the render thread has no precedence over other programs, and local sounds may break up on a busy machine: {error}"
        ),
    }
    #[cfg(unix)]
    let output = io::stdout().as_fd().try_clone_to_owned();
    #[cfg(windows)]
    let output = io::stdout().as_handle().try_clone_to_owned();
    let output = match output {
        Ok(output) => File::from(output),
        Err(error) => {
            eprintln!("neoteletext-instruments: no standard output: {error}");
            return ExitCode::FAILURE;
        }
    };
    match instruments::serve(io::stdin().lock(), output) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("neoteletext-instruments: {error}");
            ExitCode::FAILURE
        }
    }
}
