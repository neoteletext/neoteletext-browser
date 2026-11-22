//! The macOS sandbox tests' probes (`confine-probe`,
//! `tests/escape_macos.rs`): the calls a compromised interface or sound
//! helper would make to learn about another process, which its profile
//! must refuse (DEC-7471 item 6, REQ-7508). Nothing the browser ships
//! calls them.
#![expect(unsafe_code, reason = "sysctl and libproc, which the standard library does not offer (requirement 10.12)")]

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
