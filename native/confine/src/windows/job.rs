//! The job object a helper runs in: kill-on-close, one process, and the
//! UI restrictions its role allows.

#![expect(unsafe_code, reason = "the Win32 calls that create a confined process (requirement 10.12, decision 52)")]

use std::io;
use std::ptr;

use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOB_OBJECT_UILIMIT_DESKTOP, JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
    JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
    JOB_OBJECT_UILIMIT_WRITECLIPBOARD, JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicUIRestrictions,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};

use super::handles::{Owned, last_error};
use crate::Role;

/// The job the helper runs in; `memory` is its role's limit on its
/// committed memory, if it has one (`Role::memory_limit`).
pub(super) fn job(role: Role, memory: Option<usize>) -> io::Result<Owned> {
    // SAFETY: no security attributes and no name: both null, as allowed.
    let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if job == 0 {
        return Err(last_error());
    }
    let job = Owned::new(job);
    // SAFETY: an all-zero JOBOBJECT_EXTENDED_LIMIT_INFORMATION is a valid value of a plain
    // C struct.
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    // The committed memory of a script host, a decoder and a web client is
    // held to its bound by the job (`script-api.md` section 10.6,
    // DEC-7266; TODO-7601): an allocation past it fails in the process,
    // which the job's parent set and the process cannot change.
    if let Some(bytes) = memory {
        limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
        limits.ProcessMemoryLimit = bytes;
    }
    // SAFETY: the job is owned here; the limits are a live local of the size given.
    if unsafe {
        SetInformationJobObject(
            job.raw(),
            JobObjectExtendedLimitInformation,
            ptr::from_ref(&limits).cast(),
            u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).unwrap_or(0),
        )
    } == 0
    {
        return Err(last_error());
    }
    // The interface has windows and reads the clipboard for a paste; the
    // others have no business with the desktop at all. No role uses the
    // window system's handles of a process outside its job (Microsoft,
    // `JOBOBJECT_BASIC_UI_RESTRICTIONS`, `JOB_OBJECT_UILIMIT_HANDLES`:
    // "Prevents processes associated with the job from using USER handles
    // owned by processes not associated with the same job"): without it a
    // compromised interface read the title of every window on the desktop,
    // which `GetWindowTextW` gives from its cache past the integrity level
    // (security review of 3 December 2026, finding P04-3; TODO-7600 section
    // 1). The file chooser's dialog uses the interface's window, never the
    // reverse.
    let mut restrictions = JOB_OBJECT_UILIMIT_EXITWINDOWS
        | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
        | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
        | JOB_OBJECT_UILIMIT_GLOBALATOMS
        | JOB_OBJECT_UILIMIT_HANDLES;
    if role != Role::Interface {
        restrictions |= JOB_OBJECT_UILIMIT_DESKTOP | JOB_OBJECT_UILIMIT_READCLIPBOARD | JOB_OBJECT_UILIMIT_WRITECLIPBOARD;
    }
    let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS { UIRestrictionsClass: restrictions };
    // SAFETY: as above, for the UI restrictions.
    if unsafe {
        SetInformationJobObject(
            job.raw(),
            JobObjectBasicUIRestrictions,
            ptr::from_ref(&ui).cast(),
            u32::try_from(size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>()).unwrap_or(0),
        )
    } == 0
    {
        return Err(last_error());
    }
    Ok(job)
}
