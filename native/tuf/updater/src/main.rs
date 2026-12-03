//! The updater process (`installation-and-updates.md` section 3):
//! `neoteletext-updater [--proxy URL]`, started by the trusted core
//! through the broker, confined to the update host's port (or the
//! proxy's) and its staging folder (requirement 13.18). It reads the
//! core's messages on its standard input and answers on its standard
//! output (`update::wire`).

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

use std::process::ExitCode;

/// The identity this updater was built with, in its bytes, where the
/// release tool's `check` reads it and requires it to be the launcher's
/// and the broker's (findings F-24 and P14-2, TODO-7602): an updater built
/// with a test identity trusts the test keys' update host and root.
static IDENTITY_MARK: &str = release_identity::IDENTITY_MARK;

fn main() -> ExitCode {
    // Read, so the linker keeps the mark.
    let _ = std::hint::black_box(IDENTITY_MARK);
    match updater::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("neoteletext-updater: {error}");
            ExitCode::FAILURE
        }
    }
}
