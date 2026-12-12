//! The machine's physical memory, from the C library's `sysconf(3)`: the
//! number of pages of physical memory (`_SC_PHYS_PAGES`) times the size
//! of a page (`_SC_PAGESIZE`), on Linux and macOS alike. The trusted core
//! sizes from it what the sound helper may hold of every tab's sound
//! (REQ-5524, DEC-7904 item 14). On Linux the C library asks the kernel
//! by `sysinfo(2)`, which the core's system call filter allows; on macOS
//! by the `hw.memsize` name of `sysctl(3)`, which its profile allows (only
//! the names that read other processes are denied).

#![expect(unsafe_code, reason = "sysconf for the machine's physical memory, which the standard library does not offer")]

/// The bytes of physical memory the machine has; none when the system
/// does not say.
pub(crate) fn physical_memory() -> Option<u64> {
    // SAFETY: `sysconf` reads a system figure by name and touches no memory
    // of the caller's.
    let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) };
    // SAFETY: as above.
    let page_bytes = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    // A figure the system cannot give is -1: none.
    let pages = u64::try_from(pages).ok().filter(|&pages| pages > 0)?;
    let page_bytes = u64::try_from(page_bytes).ok().filter(|&bytes| bytes > 0)?;
    Some(pages.saturating_mul(page_bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every machine the browser runs on has some memory, and says so:
    /// at least a page, as many pages as the system counts.
    #[test]
    fn the_machine_says_how_much_memory_it_has() {
        let bytes = physical_memory();
        assert!(bytes.is_some_and(|bytes| bytes > 0), "{bytes:?}");
    }
}
