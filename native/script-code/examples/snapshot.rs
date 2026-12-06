//! Writes the snapshot this build made from the module and the prelude's
//! bytecode to standard output: the bytes
//! `native/script-snapshot/nt-prelude.snapshot` must hold (TODO-7704 step
//! 3). After a change to the prelude's bytecode or the module:
//!   cargo run -p neoteletext-script-code --example snapshot > native/script-snapshot/nt-prelude.snapshot

use std::io::Write as _;
use std::process::ExitCode;

/// What the build script made.
static MADE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/nt-prelude.snapshot"));

fn main() -> ExitCode {
    if MADE.is_empty() {
        eprintln!("snapshot: the build made no snapshot (its warning says why)");
        return ExitCode::FAILURE;
    }
    match std::io::stdout().lock().write_all(MADE) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("snapshot: {error}");
            ExitCode::FAILURE
        }
    }
}
