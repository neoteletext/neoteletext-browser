//! A confined start: the attribute list (inherited handles, mitigation
//! policies, no child processes, the container and its capabilities) and
//! the `CreateProcess` call that takes it, with the access list of the new
//! process and its first thread.

#![expect(unsafe_code, reason = "the Win32 calls that create a confined process (requirement 10.12, decision 52)")]

use std::io;
use std::ptr;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Security::{SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::System::SystemInformation::{USER_CET_ENVIRONMENT, USER_CET_ENVIRONMENT_WIN32_PROCESS};
use windows_sys::Win32::System::SystemServices::SE_GROUP_ENABLED;
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DETACHED_PROCESS, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
    PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY,
    PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute,
};
use windows_sys::Win32::System::WindowsProgramming::{PROCESS_CREATION_ALL_APPLICATION_PACKAGES_OPT_OUT, PROCESS_CREATION_CHILD_PROCESS_RESTRICTED};

use super::descriptor::UserAndSystem;
use super::handles::{ContainerSid, Sid, last_error, wide};
use super::process::{command_line, environment_block};
use crate::{Role, Spawn};

/// The process mitigation policies, as `winbase.h` defines them for the
/// `PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY` attribute's first 64 bits;
/// `windows-sys` does not carry these macros.
mod mitigation {
    pub const DEP_ENABLE: u64 = 0x1;
    pub const FORCE_RELOCATE_IMAGES_ALWAYS_ON: u64 = 0x1 << 8;
    pub const HEAP_TERMINATE_ALWAYS_ON: u64 = 0x1 << 12;
    pub const BOTTOM_UP_ASLR_ALWAYS_ON: u64 = 0x1 << 16;
    pub const HIGH_ENTROPY_ASLR_ALWAYS_ON: u64 = 0x1 << 20;
    pub const STRICT_HANDLE_CHECKS_ALWAYS_ON: u64 = 0x1 << 24;
    pub const WIN32K_SYSTEM_CALL_DISABLE_ALWAYS_ON: u64 = 0x1 << 28;
    pub const EXTENSION_POINT_DISABLE_ALWAYS_ON: u64 = 0x1 << 32;
    pub const PROHIBIT_DYNAMIC_CODE_ALWAYS_ON: u64 = 0x1 << 36;
    pub const CONTROL_FLOW_GUARD_ALWAYS_ON: u64 = 0x1 << 40;
    pub const IMAGE_LOAD_NO_REMOTE_ALWAYS_ON: u64 = 0x1 << 52;
    pub const IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON: u64 = 0x1 << 56;

    // The attribute's second 64 bits, `winbase.h`'s
    // `PROCESS_CREATION_MITIGATION_POLICY2_*` (Microsoft,
    // `UpdateProcThreadAttribute`, `PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY`:
    // "a pointer to a DWORD64 or to a DWORD64 array of two elements").

    /// `PROCESS_CREATION_MITIGATION_POLICY2_CET_USER_SHADOW_STACKS_ALWAYS_ON`,
    /// `(0x00000001ui64 << 28)`: hardware shadow stacks for user mode, in
    /// their compatibility mode (Windows 10 version 2004, on a processor
    /// with Control-flow Enforcement Technology).
    pub const CET_USER_SHADOW_STACKS_ALWAYS_ON: u64 = 0x1 << 28;

    /// `PROCESS_CREATION_MITIGATION_POLICY2_STRICT_CONTROL_FLOW_GUARD_ALWAYS_ON`,
    /// `(0x00000001ui64 << 8)`: no image without Control Flow Guard is
    /// loaded in the process, its own program included.
    pub const STRICT_CONTROL_FLOW_GUARD_ALWAYS_ON: u64 = 0x1 << 8;
}

/// Whether this Windows and this processor give a process user-mode
/// hardware shadow stacks: `IsUserCetAvailableInEnvironment` (Microsoft,
/// `sysinfoapi.h`, Windows 10 version 2004 and later) says so for an
/// ordinary process. Looked up by name, never imported: the browser runs
/// on Windows 10 from version 1703 (requirement 13.16), whose `kernel32`
/// lacks it, and an import a library lacks stops a program loading at all.
/// A Windows without the call knows nothing of the policy either, so the
/// answer there is no. Asked once.
fn user_shadow_stacks_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        type Available = unsafe extern "system" fn(USER_CET_ENVIRONMENT) -> windows_sys::Win32::Foundation::BOOL;
        // SAFETY: the name is a live, NUL-terminated wide string; kernel32 is mapped into
        // every process, and the handle is not counted, so it is never freed.
        let kernel = unsafe { GetModuleHandleW(wide("kernel32.dll").as_ptr()) };
        if kernel == 0 {
            return false;
        }
        // SAFETY: the module is kernel32's; the name is a NUL-terminated byte string.
        let Some(found) = (unsafe { GetProcAddress(kernel, c"IsUserCetAvailableInEnvironment".as_ptr().cast()) }) else {
            return false;
        };
        // SAFETY: the function `sysinfoapi.h` declares under this name, `BOOL
        // IsUserCetAvailableInEnvironment(DWORD UserCetEnvironment)`, with the system's
        // calling convention, which the type above is.
        let available = unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, Available>(found) };
        // SAFETY: as above; it takes a constant and touches no memory of the caller's.
        unsafe { available(USER_CET_ENVIRONMENT_WIN32_PROCESS) != 0 }
    })
}

/// The second word of a role's mitigation policy (security review of 3
/// December 2026, finding P04-4; TODO-7600 section 2): user shadow stacks
/// where this Windows and processor have them, absent where they do not,
/// since always on would stop the browser starting on every processor made
/// before them while giving no protection there. The interface and the
/// sound helper get none: they load libraries of others, input methods and
/// audio drivers, which may break under shadow stacks.
///
/// Strict Control Flow Guard
/// (`PROCESS_CREATION_MITIGATION_POLICY2_STRICT_CONTROL_FLOW_GUARD_ALWAYS_ON`,
/// TODO-7641) for the same roles: every image they load is built with
/// Control Flow Guard, their own programs by the release's build
/// (`scripts/release/build-windows.ps1`), the script host's included, whose
/// entries into the script engine's compiled code are valid call targets
/// (TODO-8332, `script-code/build.rs`). Not for the interface and the sound
/// helper, which load other makers' libraries.
fn second_policy(role: Role) -> u64 {
    if matches!(role, Role::Interface | Role::Sound) {
        return 0;
    }
    let stacks = if user_shadow_stacks_available() { mitigation::CET_USER_SHADOW_STACKS_ALWAYS_ON } else { 0 };
    stacks | mitigation::STRICT_CONTROL_FLOW_GUARD_ALWAYS_ON
}

/// How many attributes a start carries at most.
const ATTRIBUTES: u32 = 5;

/// The attribute list of a start: inherited handles, mitigation policies,
/// no child processes, the container and its capabilities, and for a less
/// privileged container its opt-out of `ALL APPLICATION PACKAGES`.
struct Attributes {
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
    /// The list's room, in 64-bit words, so it is aligned for the pointers
    /// and sizes it holds (finding F-59): bytes have no alignment.
    _storage: Vec<u64>,
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the list was initialised by `attributes` in storage this value still owns.
        unsafe { DeleteProcThreadAttributeList(self.list) };
    }
}

fn attributes(count: u32) -> io::Result<Attributes> {
    let mut size = 0_usize;
    // The first call says how much room the list needs.
    // SAFETY: a null list asks only for the size, written to a live local; the call fails
    // by design, so its result is not read.
    unsafe { InitializeProcThreadAttributeList(ptr::null_mut(), count, 0, &raw mut size) };
    let mut storage = vec![0_u64; size.div_ceil(size_of::<u64>())];
    let list: LPPROC_THREAD_ATTRIBUTE_LIST = storage.as_mut_ptr().cast();
    // SAFETY: `list` points at storage of at least `size` bytes, aligned for its fields,
    // which outlives it in `Attributes`.
    if unsafe { InitializeProcThreadAttributeList(list, count, 0, &raw mut size) } == 0 {
        return Err(last_error());
    }
    Ok(Attributes { list, _storage: storage })
}

fn add_attribute<T>(attributes: &Attributes, which: usize, value: &T, bytes: usize) -> io::Result<()> {
    add_attribute_at(attributes, which, ptr::from_ref(value).cast::<std::ffi::c_void>(), bytes)
}

fn add_attribute_at(attributes: &Attributes, which: usize, value: *const std::ffi::c_void, bytes: usize) -> io::Result<()> {
    // SAFETY: the list is initialised; `value` points at `bytes` bytes the caller keeps
    // alive until CreateProcessW has read them (locals of `start`).
    if unsafe { UpdateProcThreadAttribute(attributes.list, 0, which, value.cast_mut(), bytes, ptr::null_mut(), ptr::null()) } == 0 {
        return Err(last_error());
    }
    Ok(())
}

/// Starts the helper in its container `sid`, with `capabilities`, its
/// standard handles `standard`, input, output and error (none, 0, when the
/// broker has no standard error to relay to), its process and first thread
/// opening only as `access` allows.
pub(super) fn start(
    spawn: &Spawn<'_>,
    inherited: &[HANDLE],
    standard: [HANDLE; 3],
    sid: &ContainerSid,
    capability_sids: &[Sid],
    access: &UserAndSystem,
    desktop: Option<&[u16]>,
) -> io::Result<PROCESS_INFORMATION> {
    let [stdin, stdout, stderr] = standard;
    let attributes = attributes(ATTRIBUTES)?;
    // Only the pipes reach the helper, whatever else the core has open.
    add_attribute_at(&attributes, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, inherited.as_ptr().cast(), size_of_val(inherited))?;
    let mut policy = mitigation::DEP_ENABLE
        | mitigation::FORCE_RELOCATE_IMAGES_ALWAYS_ON
        | mitigation::HEAP_TERMINATE_ALWAYS_ON
        | mitigation::BOTTOM_UP_ASLR_ALWAYS_ON
        | mitigation::HIGH_ENTROPY_ASLR_ALWAYS_ON
        | mitigation::STRICT_HANDLE_CHECKS_ALWAYS_ON
        | mitigation::EXTENSION_POINT_DISABLE_ALWAYS_ON
        | mitigation::PROHIBIT_DYNAMIC_CODE_ALWAYS_ON
        | mitigation::CONTROL_FLOW_GUARD_ALWAYS_ON
        | mitigation::IMAGE_LOAD_NO_REMOTE_ALWAYS_ON
        | mitigation::IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON;
    // No window system for those without a window. The sound helper keeps
    // it, Core Audio's COM apartments perhaps needing it, but on a window
    // station of its own (`station`, TODO-8331), as the reference model's
    // audio service runs.
    if matches!(spawn.role, Role::Decoder | Role::Script | Role::Instruments | Role::Network | Role::Core | Role::Updater) {
        policy |= mitigation::WIN32K_SYSTEM_CALL_DISABLE_ALWAYS_ON;
    }
    let policy = [policy, second_policy(spawn.role)];
    add_attribute(&attributes, PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY as usize, &policy, size_of_val(&policy))?;
    let no_children: u32 = PROCESS_CREATION_CHILD_PROCESS_RESTRICTED;
    add_attribute(&attributes, PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY as usize, &no_children, size_of::<u32>())?;
    // Enabled is what a capability carries.
    let enabled = u32::try_from(SE_GROUP_ENABLED).unwrap_or(0);
    let capabilities: Vec<SID_AND_ATTRIBUTES> = capability_sids.iter().map(|sid| SID_AND_ATTRIBUTES { Sid: sid.raw(), Attributes: enabled }).collect();
    let security = SECURITY_CAPABILITIES {
        AppContainerSid: sid.raw(),
        Capabilities: capabilities.as_ptr().cast_mut(),
        CapabilityCount: u32::try_from(capabilities.len()).unwrap_or(0),
        Reserved: 0,
    };
    add_attribute(&attributes, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize, &security, size_of::<SECURITY_CAPABILITIES>())?;
    let opt_out: u32 = PROCESS_CREATION_ALL_APPLICATION_PACKAGES_OPT_OUT;
    if matches!(spawn.role, Role::Decoder | Role::Script | Role::Instruments | Role::Core) {
        add_attribute(&attributes, PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY as usize, &opt_out, size_of::<u32>())?;
    }
    // SAFETY: an all-zero STARTUPINFOEXW is a valid value of a plain C struct.
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = u32::try_from(size_of::<STARTUPINFOEXW>()).unwrap_or(0);
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = stdin;
    startup.StartupInfo.hStdOutput = stdout;
    // Named, never found by its place in the inherited list: with no
    // standard error, the third handle there is the interface's channel
    // to the broker, and as its standard error the interface's first
    // report went into that channel and it ended at once, as did the whole
    // browser started from the Start menu (measured in the Windows virtual
    // machine on 4 November 2026).
    startup.StartupInfo.hStdError = stderr;
    // `station\desktop`, NUL-terminated, alive for the call; none for the
    // caller's own.
    startup.StartupInfo.lpDesktop = desktop.map_or(ptr::null_mut(), |name| name.as_ptr().cast_mut());
    startup.lpAttributeList = attributes.list;
    let program = wide(spawn.program);
    let mut line = command_line(spawn.program.as_os_str(), spawn.arguments);
    let mut environment = environment_block(spawn.environment);
    // Detached from the broker's console, if it has one: a helper with a
    // console could write its input, as if typed into the shell that
    // started the browser (decision 100 item 1, finding F-22). Not
    // `CREATE_NO_WINDOW`, which gives the helper a console of its own: its
    // host process is a child the helper may not have, and every role
    // failed to start with 0xC0000142 (measured 24 October 2026).
    let flags = EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | DETACHED_PROCESS;
    // SAFETY: likewise PROCESS_INFORMATION, which the call writes.
    let mut information: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // The process and its first thread are given an access list, never the
    // default one, which grants their whole container: every other process
    // of the role could open them (security review of 3 December 2026,
    // finding P04-1; Microsoft, `CreateProcessW`: "If lpProcessAttributes is
    // NULL ... the process gets a default security descriptor").
    let process_attributes = access.attributes();
    let thread_attributes = access.attributes();
    // SAFETY: every pointer is to a live local of this function (the program and the
    // mutable command line and environment block, NUL-terminated, the two security
    // attributes and the descriptor they name) or to the startup information and its
    // attribute list, all alive for the call.
    let started = unsafe {
        CreateProcessW(
            program.as_ptr(),
            line.as_mut_ptr(),
            &raw const process_attributes,
            &raw const thread_attributes,
            1,
            flags,
            environment.as_mut_ptr().cast(),
            ptr::null(),
            &raw const startup.StartupInfo,
            &raw mut information,
        )
    };
    if started == 0 {
        return Err(last_error());
    }
    Ok(information)
}
