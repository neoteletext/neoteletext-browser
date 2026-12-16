//! The operating system's limit on a process's memory (`setrlimit(2)`),
//! which a script host sets on itself before it reads anything
//! (`script-api.md` sections 10.6 and 11.1, DEC-7266): the WebAssembly
//! container bounds what a script's own memory may grow to, and this
//! bounds the whole process around it, whatever a fault in the
//! interpreter or the host lets a script make it hold. A decoder and a
//! web client set theirs the same way (TODO-7601, `Role::memory_limit`):
//! whatever a channel's bytes or a compromised script host make them
//! hold comes out of their own bound, not the viewer's machine.
//!
//! On Linux, which alone sets it: `RLIMIT_DATA`, which since Linux 4.7
//! counts the heap and every private writable mapping, so every byte the
//! process can write that is its own. Address space merely reserved is
//! not counted, which is why it is this limit and not `RLIMIT_AS`: the C
//! library reserves 64 MiB of addresses for each thread's allocator,
//! written or not, and a limit on addresses would count the watchdog
//! thread's reservation as memory held, as it would wasmtime's guard
//! pages.
//!
//! macOS 15.6 refuses both limits with `EINVAL` for any figure below the
//! process's virtual size (measured 6 December 2026, `docs/sandboxing.md`
//! section 17.3), so there the parent holds the bound from outside
//! (`memory_bound`, DEC-7828).
//!
//! Both the soft and the hard limit are set, and a hard limit is raised
//! only with a privilege no helper has, in its own user namespace or out
//! of it (`capable(CAP_SYS_RESOURCE)` is asked of the first namespace).

#![expect(unsafe_code, reason = "setrlimit, which the standard library does not offer")]

use std::io;

/// The limits that hold a process's own memory on this platform.
const MEMORY_LIMITS: &[libc::__rlimit_resource_t] = &[libc::RLIMIT_DATA];

/// Holds this process's memory to `bytes` from now on, for good.
///
/// # Errors
/// When a limit cannot be set: the process then holds no such limit and
/// must end (decision 58).
pub(crate) fn limit_memory(bytes: usize) -> io::Result<()> {
    let bytes = libc::rlim_t::try_from(bytes).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let limit = libc::rlimit { rlim_cur: bytes, rlim_max: bytes };
    for &resource in MEMORY_LIMITS {
        // SAFETY: `setrlimit` reads the one `rlimit` it is given, which
        // lives for the call; lowering a limit needs no privilege.
        if unsafe { libc::setrlimit(resource, &raw const limit) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// Section 10.6: the figure is the specification's 268,435,456
    /// (DEC-8338 item 4; it was 134,217,728).
    #[test]
    fn the_script_hosts_memory_is_the_specifications_figure() {
        assert_eq!(crate::SCRIPT_MEMORY_BYTES, 268_435_456);
    }
}
