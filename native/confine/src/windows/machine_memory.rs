//! The machine's physical memory, from Windows's `GlobalMemoryStatusEx`
//! (its `ullTotalPhys`). The trusted core sizes from it what the sound
//! helper may hold of every tab's sound (REQ-5524, DEC-7904 item 14).

#![expect(unsafe_code, reason = "GlobalMemoryStatusEx for the machine's physical memory, which the standard library does not offer")]

use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

/// The bytes of physical memory the machine has; none when Windows does
/// not say.
pub(crate) fn physical_memory() -> Option<u64> {
    // SAFETY: an all-zero MEMORYSTATUSEX is a valid value of a plain C
    // struct.
    let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    // The call reads the structure's own size from it first.
    status.dwLength = u32::try_from(size_of::<MEMORYSTATUSEX>()).ok()?;
    // SAFETY: the call writes into the live local it is given, whose
    // length it was told.
    if unsafe { GlobalMemoryStatusEx(&raw mut status) } == 0 {
        return None;
    }
    Some(status.ullTotalPhys).filter(|&bytes| bytes > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every machine the browser runs on has some memory, and says so.
    #[test]
    fn the_machine_says_how_much_memory_it_has() {
        let bytes = physical_memory();
        assert!(bytes.is_some_and(|bytes| bytes > 0), "{bytes:?}");
    }
}
