//! The script engine's compiled code (the owner's DEC-7693 version 2;
//! DEC-7699 items 1, 4 and 6; DESIGN.md sections 2.1, 3 and 4): the
//! browser's QuickJS module, compiled by Cranelift when the browser is
//! built, held in the program's own executable section, and loaded where
//! it lies, so that a process running scripts never makes memory
//! executable.
//!
//! The crate holds only what that needs: the engine configuration the
//! build script and the program share ([`config`]), the embedded image and
//! its one load ([`loaded`]), the epoch's advance ([`advance_epoch`]), and
//! the memory a container's first context starts from ([`snapshot`]).
//! The script library ([`neoteletext-script`]) runs containers on it.
//!
//! [`neoteletext-script`]: ../neoteletext_script/index.html

mod config;
mod image;
mod snapshot;

pub use config::{IMAGE_ALIGNMENTS, MAX_WASM_STACK_BYTES, NEEDED_FEATURES, config, image_alignment, largest_section_alignment};
pub use image::{Loaded, advance_epoch, image, loaded};
pub use snapshot::Snapshot;

/// The snapshot the build script made ([`Snapshot`]): plain data, read by
/// the program like any other constant.
static SNAPSHOT_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/nt-prelude.snapshot"));

/// The snapshot of a container after the browser's own prelude ran, which
/// a container's first context starts from (TODO-7704 step 3); none if
/// the build wrote it wrong, which the crate's tests rule out.
#[must_use]
pub fn snapshot() -> Option<Snapshot<'static>> {
    snapshot::decode(SNAPSHOT_BYTES)
}
