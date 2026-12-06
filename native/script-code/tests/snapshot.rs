//! The committed snapshot after the prelude (TODO-7704 step 3) is the one
//! the build makes now from the module and the prelude's bytecode, so the
//! program restores it, and the broker's shared image of it is the same.

/// What the build script made.
static MADE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/nt-prelude.snapshot"));

#[test]
fn the_committed_snapshot_is_the_one_the_build_made() {
    assert!(!MADE.is_empty(), "the build made no snapshot: its warning says why");
    assert!(
        MADE == neoteletext_script_snapshot::BYTES,
        "native/script-snapshot/nt-prelude.snapshot is not the snapshot the prelude makes now: \
         write it again with `cargo run -p neoteletext-script-code --example snapshot > native/script-snapshot/nt-prelude.snapshot`"
    );
    assert!(neoteletext_script_code::snapshot().is_some(), "the program does not use the committed snapshot");
}
