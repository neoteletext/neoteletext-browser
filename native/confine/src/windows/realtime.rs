//! The instrument process's render thread on Windows (DEC-8106): the
//! multimedia class scheduler's "Pro Audio" task at its critical priority,
//! or, refused, the normal class's time-critical priority, as
//! `sandboxing.md` section 18 gives them. The task raises the thread
//! into the real-time band while it lives and keeps a share of each
//! processor for everything else (the scheduler's `SystemResponsiveness`,
//! 20 per cent by default). The thread keeps the task until it ends, with
//! its process.
#![expect(unsafe_code, reason = "AvSetMmThreadCharacteristicsW, AvSetMmThreadPriority and SetThreadPriority, Win32 calls with no safe binding")]

use windows_sys::Win32::System::Threading::{
    AVRT_PRIORITY_CRITICAL, AvSetMmThreadCharacteristicsW, AvSetMmThreadPriority, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows_sys::w;

/// Joins the calling thread to the "Pro Audio" task, or raises its
/// priority; what it was given is described.
///
/// # Errors
/// When both are refused.
pub fn pro_audio() -> Result<String, String> {
    let mut index = 0_u32;
    // SAFETY: the task's name is a constant wide string ending in a NUL,
    // and the index is a live u32 the call writes.
    let task = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &raw mut index) };
    if task != 0 {
        // SAFETY: the handle is the one the scheduler just gave this thread.
        let critical = unsafe { AvSetMmThreadPriority(task, AVRT_PRIORITY_CRITICAL) } != 0;
        return Ok(format!(
            "the multimedia class scheduler's Pro Audio task, {}",
            if critical { "at its critical priority" } else { "at its own priority (the critical one was refused)" }
        ));
    }
    let refused = std::io::Error::last_os_error();
    // SAFETY: the pseudo-handle of the calling thread needs no closing, and
    // the priority is one of the documented levels.
    if unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) } != 0 {
        return Ok(format!("the time-critical priority (the multimedia class scheduler refused: {refused})"));
    }
    Err(format!("the multimedia class scheduler refused ({refused}), and so did the time-critical priority ({})", std::io::Error::last_os_error()))
}
