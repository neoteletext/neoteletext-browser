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

pub use config::{IMAGE_ALIGNMENTS, MAX_WASM_STACK_BYTES, NEEDED_FEATURES, config, image_alignment, largest_section_alignment};
pub use image::{Loaded, advance_epoch, image, loaded};
pub use neoteletext_script_snapshot::Snapshot;

/// Whether the committed snapshot is the one this build made from the
/// module and the prelude's bytecode (the build script says when not).
const SNAPSHOT_CURRENT: bool = option_env!("NT_SNAPSHOT_STALE").is_none();

/// The snapshot of a container after the browser's own prelude ran, which
/// a container's first context starts from (TODO-7704 step 3): the
/// committed one (`neoteletext-script-snapshot`), and none when it is not
/// the one this build made, so that a stale snapshot is never restored
/// under another prelude or module.
#[must_use]
pub fn snapshot() -> Option<Snapshot<'static>> {
    if SNAPSHOT_CURRENT { neoteletext_script_snapshot::snapshot() } else { None }
}
