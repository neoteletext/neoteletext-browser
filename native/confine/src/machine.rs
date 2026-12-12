//! What the machine has, as the operating system says: its physical
//! memory, from which the trusted core sizes what the sound helper may
//! hold of every tab's sound (REQ-5524, DEC-7904 item 14).

/// The bytes of physical memory the machine has; none where the system
/// does not say.
#[must_use]
pub fn physical_memory() -> Option<u64> {
    #[cfg(unix)]
    return crate::unix::physical_memory();
    #[cfg(windows)]
    return crate::windows::physical_memory();
    #[cfg(not(any(unix, windows)))]
    None
}
