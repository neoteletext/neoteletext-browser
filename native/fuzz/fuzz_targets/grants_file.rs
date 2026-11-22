//! `grants.txt`, the broker's kept grants (DEC-1551 item 1): what is read
//! back writes the same, at a fixed moment, with the grants expired then
//! dropped (REQ-7507).
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = core::str::from_utf8(data) else { return };
    /// A moment the grants are read at: a time a file could hold.
    const NOW: u64 = 1_800_000_000;
    let (grants, _) = neoteletext::grants::Grants::parse(text, NOW);
    assert!(grants.len() <= neoteletext::grants::MAX_GRANTS);
    assert_eq!(neoteletext::grants::Grants::parse(&grants.to_text(), NOW).0, grants);
});
