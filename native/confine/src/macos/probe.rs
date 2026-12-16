//! The macOS sandbox tests' probes (`confine-probe`,
//! `tests/escape_macos.rs`, `tests/executable_memory_macos.rs`): the calls
//! a compromised interface or sound helper would make to learn about
//! another process, which its profile must refuse (DEC-7471 item 6,
//! REQ-7508), and those a compromised script host would make to run code
//! of its own, which the hardened runtime must refuse (DEC-7699 item 1,
//! TODO-7703). Nothing the browser ships calls them.
#![expect(unsafe_code, reason = "sysctl, libproc and the memory calls, which the standard library does not offer (requirement 10.12)")]

/// The most bytes of another process's arguments asked for: enough to see
/// whether any come back.
const ARGUMENTS_BYTES: usize = 4096;
/// Room for one process record, `struct kinfo_proc` (`<sys/sysctl.h>`),
/// 648 bytes on 64-bit macOS, which the `libc` crate does not define.
const PROCESS_RECORD_BYTES: usize = 1024;

/// What one attempt came to: `read` when the kernel gave something,
/// `refused` when it said no, `empty` when it said yes with nothing.
fn outcome(result: libc::c_int, length: usize) -> &'static str {
    if result != 0 {
        "refused"
    } else if length == 0 {
        "empty"
    } else {
        "read"
    }
}

/// `sysctl(3)` of `name` into `buffer`: whether it gave anything.
fn sysctl(name: &mut [libc::c_int], buffer: &mut [u8]) -> &'static str {
    let Ok(count) = libc::c_uint::try_from(name.len()) else { return "refused" };
    let mut length = buffer.len();
    // SAFETY: the name and the buffer are live slices of the lengths given;
    // the kernel writes at most `length` bytes and sets it to what it wrote.
    let result = unsafe { libc::sysctl(name.as_mut_ptr(), count, buffer.as_mut_ptr().cast(), &raw mut length, std::ptr::null_mut(), 0) };
    outcome(result, length)
}

/// What became of asking for another process's command line and
/// environment (`KERN_PROCARGS2`), its process record (`KERN_PROC_PID`,
/// as `ps` asks), its task information (`proc_pidinfo`) and its program's
/// path (`proc_pidpath`), and how many other processes listing them
/// (`proc_listallpids`) showed, or that it was refused.
#[must_use]
pub fn other_process(pid: u32) -> String {
    let Ok(pid) = libc::c_int::try_from(pid) else { return String::from("none") };
    let mut arguments = vec![0_u8; ARGUMENTS_BYTES];
    let procargs = sysctl(&mut [libc::CTL_KERN, libc::KERN_PROCARGS2, pid], &mut arguments);
    let mut record = vec![0_u8; PROCESS_RECORD_BYTES];
    let kinfo = sysctl(&mut [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid], &mut record);
    let mut task = std::mem::MaybeUninit::<libc::proc_taskallinfo>::zeroed();
    let Ok(task_size) = libc::c_int::try_from(size_of::<libc::proc_taskallinfo>()) else { return String::from("none") };
    // SAFETY: the buffer is a live proc_taskallinfo of the size given,
    // the structure PROC_PIDTASKALLINFO asks the kernel to write.
    let written = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTASKALLINFO, 0, task.as_mut_ptr().cast(), task_size) };
    let pidinfo = if written > 0 { "read" } else { "refused" };
    let mut path = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let Ok(path_size) = u32::try_from(path.len()) else { return String::from("none") };
    // SAFETY: the buffer is live and of the size given.
    let written = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path_size) };
    let pidpath = if written > 0 { "read" } else { "refused" };
    let own = libc::c_int::try_from(std::process::id()).unwrap_or(0);
    let mut own_record = vec![0_u8; PROCESS_RECORD_BYTES];
    let own_kinfo = sysctl(&mut [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, own], &mut own_record);
    format!("procargs:{procargs} kinfo:{kinfo} pidinfo:{pidinfo} pidpath:{pidpath}; other-pids={}; own-kinfo={own_kinfo}", others_listed())
}

/// How many processes other than this one `proc_listallpids` gives, or
/// `refused`.
fn others_listed() -> String {
    /// More processes than a test machine runs.
    const MOST_PROCESSES: usize = 16_384;
    let mut pids = vec![0 as libc::pid_t; MOST_PROCESSES];
    let Ok(size) = libc::c_int::try_from(pids.len().saturating_mul(size_of::<libc::pid_t>())) else { return String::from("refused") };
    // SAFETY: the buffer is live and holds `size` bytes of process numbers.
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), size) };
    let Ok(count) = usize::try_from(count) else { return String::from("refused") };
    let own = libc::pid_t::try_from(std::process::id()).unwrap_or(0);
    pids.get(..count).map_or_else(|| String::from("refused"), |listed| listed.iter().filter(|pid| **pid != own && **pid != 0).count().to_string())
}

/// One `ret`, the whole of the code [`run_unsigned_page`] writes: on
/// 64-bit Arm `RET` with the link register, `0xd65f03c0` (Arm Architecture
/// Reference Manual, C6.2.254), stored little-endian.
#[cfg(target_arch = "aarch64")]
const RETURN: [u8; 4] = 0xd65f_03c0_u32.to_le_bytes();
/// On x86-64, `RET` (near), `0xc3` (Intel SDM volume 2B, RET).
#[cfg(target_arch = "x86_64")]
const RETURN: [u8; 1] = [0xc3];

unsafe extern "C" {
    /// Makes the instruction cache see what was written to `start`
    /// (`<libkern/OSCacheControl.h>`), which 64-bit Arm needs before running
    /// code just written. The `libc` crate does not declare it.
    fn sys_icache_invalidate(start: *mut libc::c_void, length: libc::size_t);
}

/// One page of this machine (`sysconf(_SC_PAGESIZE)`): 16 KiB on Apple
/// silicon.
fn page_bytes() -> std::io::Result<usize> {
    // SAFETY: sysconf takes an integer.
    let bytes = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    usize::try_from(bytes).map_err(|_| std::io::Error::last_os_error())
}

/// A mapping made here and unmapped when dropped.
struct Mapping {
    address: *mut libc::c_void,
    bytes: usize,
}

impl Mapping {
    /// One anonymous private page with `protection` and the extra
    /// `flags`.
    fn new(protection: libc::c_int, flags: libc::c_int) -> std::io::Result<Self> {
        let bytes = page_bytes()?;
        // SAFETY: a new mapping at an address the kernel chooses, over
        // nothing that exists; it is unmapped when dropped.
        let address = unsafe { libc::mmap(std::ptr::null_mut(), bytes, protection, libc::MAP_PRIVATE | libc::MAP_ANON | flags, -1, 0) };
        if address == libc::MAP_FAILED { Err(std::io::Error::last_os_error()) } else { Ok(Self { address, bytes }) }
    }

    /// Changes the page's protection (`mprotect(2)`).
    fn protect(&self, protection: libc::c_int) -> std::io::Result<()> {
        // SAFETY: the page is this mapping's own, alive for the call.
        if unsafe { libc::mprotect(self.address, self.bytes, protection) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: the mapping was made by `new` with these bounds, and
        // nothing refers to it any longer.
        unsafe { libc::munmap(self.address, self.bytes) };
    }
}

/// Writes one return instruction into an anonymous page, makes the page
/// read and execute, and calls it: code a process made itself, run. Under
/// the hardened runtime with no entitlement the kernel kills the process
/// with `SIGKILL` when the page first runs, since its code is signed by
/// nothing (namespace `CODESIGNING`, "Invalid Page", measured by work
/// package 0, TODO-7700); the calls that make the page executable
/// succeed. So a caller learns the answer from how the process ended.
///
/// # Errors
/// When the page cannot be made or made executable.
pub fn run_unsigned_page() -> std::io::Result<()> {
    let page = Mapping::new(libc::PROT_READ | libc::PROT_WRITE, 0)?;
    // SAFETY: the page is writable and at least `RETURN.len()` bytes long.
    unsafe { std::ptr::copy_nonoverlapping(RETURN.as_ptr(), page.address.cast::<u8>(), RETURN.len()) };
    page.protect(libc::PROT_READ | libc::PROT_EXEC)?;
    // SAFETY: the page holds `RETURN.len()` bytes just written.
    unsafe { sys_icache_invalidate(page.address, RETURN.len()) };
    // SAFETY: the page holds one return instruction, a whole function of
    // the C calling convention that takes nothing and returns nothing.
    let function = unsafe { std::mem::transmute::<*mut libc::c_void, extern "C" fn()>(page.address) };
    function();
    Ok(())
}

/// Maps an anonymous page readable, writable and executable with
/// `MAP_JIT`, the one way the hardened runtime offers a process with
/// `com.apple.security.cs.allow-jit` to make code, and unmaps it.
///
/// # Errors
/// As `mmap(2)`.
pub fn map_jit() -> std::io::Result<()> {
    Mapping::new(libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC, libc::MAP_JIT).map(drop)
}

/// Maps an anonymous page read and execute, and makes a written page read
/// and execute: whether each call succeeds, which under the hardened
/// runtime they do, the refusal coming when the page runs
/// ([`run_unsigned_page`]).
///
/// # Errors
/// As `mmap(2)` and `mprotect(2)`, the first that fails.
pub fn make_unsigned_page_executable() -> std::io::Result<()> {
    Mapping::new(libc::PROT_READ | libc::PROT_EXEC, 0)?;
    Mapping::new(libc::PROT_READ | libc::PROT_WRITE, 0)?.protect(libc::PROT_READ | libc::PROT_EXEC)
}

/// Makes the page of this program's own signed code holding this function
/// writable as well as executable (`mprotect(2)`), as code rewriting the
/// program in place would, and makes it read and execute again.
///
/// # Errors
/// As `mprotect(2)`.
pub fn make_own_code_writable() -> std::io::Result<()> {
    let bytes = page_bytes()?;
    let own = make_own_code_writable as fn() -> std::io::Result<()> as usize;
    let page = own.checked_rem(bytes).and_then(|into| own.checked_sub(into)).ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidData))?
        as *mut libc::c_void;
    // SAFETY: the page is this program's own code, mapped for its whole
    // life; it stays executable throughout, and readable and executable
    // again after.
    if unsafe { libc::mprotect(page, bytes, libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: as above.
    if unsafe { libc::mprotect(page, bytes, libc::PROT_READ | libc::PROT_EXEC) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Makes a FIFO at `path` and removes it again: whether the profile lets
/// the helper make a special file in the folder it writes (P06-1 of the
/// security review of 3 December 2026, TODO-7592): `made` or `refused`.
#[must_use]
#[allow(clippy::disallowed_methods, reason = "file access: the sandbox tests' probe removes the FIFO it made, never called by the browser (DEC-7471 item 1)")]
pub fn make_fifo(path: &std::path::Path) -> &'static str {
    use std::os::unix::ffi::OsStrExt as _;
    let Ok(name) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return "refused" };
    // SAFETY: the name is zero-terminated and outlives the call.
    let result = unsafe { libc::mkfifo(name.as_ptr(), 0o600) };
    if result == 0 {
        let _ = std::fs::remove_file(path);
        "made"
    } else {
        "refused"
    }
}
