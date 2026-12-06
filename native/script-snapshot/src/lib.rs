//! The snapshot a script container's first context starts from (DESIGN.md
//! section 4.4 item 4; DEC-7699 item 8, TODO-7704 step 3): the script
//! engine's linear memory after QuickJS started, one context was made and
//! the browser's own prelude ran in it, and that context was set aside
//! unnumbered (`nt_context_set_aside` in `qjs/shim.c`).
//!
//! The build script of `neoteletext-script-code` makes it by running the
//! module as a container would, before any page exists; the bytes it made
//! are committed here as `nt-prelude.snapshot`, and that build refuses to
//! use them (and its test fails) unless they are the ones it made. They
//! are committed, not taken from that build, so that two programs can
//! hold the same bytes:
//! - the script engine, which restores them over a fresh instance's
//!   memory, by copying the runs, or on Linux by mapping a shared image of
//!   them copy-on-write;
//! - the broker, which makes that shared image once (TODO-7704's
//!   copy-on-write image, a sealed memory file) and gives it to every
//!   script host. The broker's program may hold no WebAssembly runtime,
//!   not even as a build dependency (requirement 1.3, REQ-661), so it
//!   could not depend on the crate that makes the snapshot.
//!
//! After a change to the prelude, its bytecode or the module, write them
//! again: `cargo run -p neoteletext-script-code --example snapshot >
//! native/script-snapshot/nt-prelude.snapshot`.

mod format;

pub use format::{IDENTITY_BYTES, Snapshot, decode};

/// The committed snapshot, as plain data.
pub static BYTES: &[u8] = include_bytes!("../nt-prelude.snapshot");

/// The committed snapshot; none if it is not whole (the build of
/// `neoteletext-script-code` and its test rule that out).
#[must_use]
pub fn snapshot() -> Option<Snapshot<'static>> {
    decode(BYTES)
}
