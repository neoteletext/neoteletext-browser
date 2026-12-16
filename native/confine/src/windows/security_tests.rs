//! The Windows sandbox's tests from the security review of 3 December 2026,
//! group C (TODO-7589, TODO-7600), with the by-hand checks C1 and C6 of its
//! report on the macOS and Windows sandboxes as tests to run; those that
//! need the window system, with check C3, are `tests/windows_desktop.rs`.
//! They use only what the code before the fixes already had, so this file
//! and its one `mod` line copy onto that code, where each regression test
//! fails. Each starts a copy of this test program, confined as a helper
//! is, as its probe (`security_probe`). Nothing here may import the window
//! system's libraries: a probe in a role without the window system could
//! not start (`STATUS_DLL_INIT_FAILED`).

#![expect(unsafe_code, reason = "the Win32 calls a compromised helper would make, tried as a helper (requirement 10.12, decision 52)")]
#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, Lines, Read as _};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_DYNAMIC_CODE_BLOCKED, GetHandleInformation, GetLastError, HANDLE, HANDLE_FLAG_INHERIT, LocalFree, PSID,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, PIPE_ACCESS_DUPLEX};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::FSCTL_SET_REPARSE_POINT;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualProtect,
};
use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT};
use windows_sys::Win32::System::SystemInformation::{IsUserCetAvailableInEnvironment, USER_CET_ENVIRONMENT_WIN32_PROCESS};
use windows_sys::Win32::System::SystemServices::IO_REPARSE_TAG_MOUNT_POINT;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, GetProcessId, GetProcessMitigationPolicy, OpenProcess, OpenProcessToken, OpenThread,
    PROCESS_DUP_HANDLE, PROCESS_MITIGATION_POLICY, PROCESS_VM_READ, ProcessControlFlowGuardPolicy, ProcessDynamicCodePolicy, ProcessUserShadowStackPolicy,
    THREAD_SET_CONTEXT,
};

use super::handles::{Owned, pipe, sid_text, wide};
use super::*;
use crate::broker::{Opening, write_opening};
use crate::environment;

/// Every role a helper is started in.
const ALL_ROLES: [Role; 7] = [Role::Decoder, Role::Script, Role::Network, Role::Interface, Role::Core, Role::Sound, Role::Updater];
/// The roles that run several processes at once, one for each channel,
/// tab or jar (DEC-6990, DEC-7266).
const MANY_AT_ONCE: [Role; 3] = [Role::Decoder, Role::Script, Role::Network];
/// The roles that load no library of another's, which get user shadow
/// stacks where available (finding P04-4): all but the interface and the
/// sound helper.
const OWN_LIBRARIES_ONLY: [Role; 5] = [Role::Decoder, Role::Script, Role::Network, Role::Core, Role::Updater];

/// What a copy of this test program does as a probe: one of the `MODE_`
/// values.
const PROBE: &str = "NEOTELETEXT_SECURITY_PROBE";
/// Says its process and a later thread's numbers, then waits for its
/// input to close.
const MODE_WAIT: &str = "wait";
/// Opens the process and the thread `TARGET_PROCESS` and `TARGET_THREAD`
/// name, as a compromised helper would its sibling.
const MODE_OPEN: &str = "open";
/// Check C6: makes a mount point in `FOLDER` aimed at `TARGET`.
const MODE_JUNCTION: &str = "junction";
/// Check C6: writes a file in `TARGET`.
const MODE_WRITE: &str = "write";
/// Makes memory executable both ways a compromised script host would
/// (DEC-7699 item 1, TODO-7703), says what became of each, then waits for
/// its input to close, so its policy can be read meanwhile.
const MODE_DYNAMIC_CODE: &str = "dynamic-code";
const MODE_SELF: &str = "self";
/// The process a probe opens.
const TARGET_PROCESS: &str = "NEOTELETEXT_SECURITY_TARGET_PROCESS";
/// The thread a probe opens.
const TARGET_THREAD: &str = "NEOTELETEXT_SECURITY_TARGET_THREAD";
/// The folder a probe may write, its role's grant.
const FOLDER: &str = "NEOTELETEXT_SECURITY_FOLDER";
/// A folder outside every grant, standing for the user's documents.
const TARGET: &str = "NEOTELETEXT_SECURITY_TARGET";
/// The mount point a C6 probe tries to make in its folder.
const JUNCTION: &str = "junction";
/// The file a C6 probe tries to write.
const WRITTEN: &str = "written-by-a-container.txt";

/// `PROCESS_MITIGATION_USER_SHADOW_STACK_POLICY`'s `EnableUserShadowStack`,
/// its first bit field (`winnt.h`).
const USER_SHADOW_STACK_ENABLED: u32 = 1;
/// `PROCESS_MITIGATION_DYNAMIC_CODE_POLICY`'s `ProhibitDynamicCode`, its
/// first bit field (`winnt.h`): Arbitrary Code Guard.
const PROHIBIT_DYNAMIC_CODE: u32 = 1;
/// The memory a dynamic-code probe asks for: one page.
const DYNAMIC_CODE_PROBE_BYTES: usize = 4096;
/// Room for what `GetTokenInformation(TokenUser)` writes, in 64-bit words,
/// aligned for it: a `TOKEN_USER` and the longest SID (68 bytes,
/// `SECURITY_MAX_SID_SIZE` in `winnt.h`), with room to spare.
const TOKEN_USER_WORDS: usize = 32;
/// Bytes in one UTF-16 unit of a path in a reparse buffer.
const UNIT_BYTES: u16 = 2;
/// The mount point buffer's four 16-bit fields before its path buffer
/// (`ntifs.h`, `REPARSE_DATA_BUFFER.MountPointReparseBuffer`).
const MOUNT_POINT_FIELDS_BYTES: u16 = 8;
/// The namespace prefix of a mount point's substitute name (Microsoft,
/// "Reparse Point Tags", `IO_REPARSE_TAG_MOUNT_POINT`).
const NT_PREFIX: &str = r"\??\";
/// The squatter serves one connection.
const SQUATTER_INSTANCES: u32 = 1;
/// The most bytes a squatter records of what reaches it.
const MOST_RECORDED: u64 = 64 * 1024;
/// The pipe the squatter, a second local account, serves with an access
/// list that lets anyone in (TODO-7600 section 3).
const SQUATTED_PIPE: &str = r"\\.\pipe\NeoTeletext-squatted-by-another-account";
/// An access list in the security descriptor language that grants
/// Everyone everything (Microsoft, "Security Descriptor String Format").
const EVERYONE_EVERYTHING: &str = "D:(A;;GA;;;WD)";
/// SYSTEM in the security descriptor language.
const SYSTEM_ALIAS: &str = "SY";

/// The probe: run by the tests below, never on its own.
#[test]
fn security_probe() {
    let Some(mode) = std::env::var_os(PROBE) else { return };
    match mode.to_string_lossy().as_ref() {
        MODE_WAIT => wait(),
        MODE_OPEN => open_sibling(),
        MODE_SELF => {
            // SAFETY: OpenProcess takes constants and a number, and returns a handle or none;
            // GetCurrentProcessId takes nothing.
            println!("SELF {}", opened(unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, GetCurrentProcessId()) }));
        }

        MODE_JUNCTION => {
            let folder = PathBuf::from(std::env::var_os(FOLDER).unwrap());
            let target = PathBuf::from(std::env::var_os(TARGET).unwrap());
            println!("JUNCTION {}", make_junction(&folder.join(JUNCTION), &target));
        }
        MODE_WRITE => {
            let target = PathBuf::from(std::env::var_os(TARGET).unwrap());
            println!("WRITE {}", std::fs::write(target.join(WRITTEN), b"x").map_or("refused", |()| "wrote"));
        }
        MODE_DYNAMIC_CODE => {
            println!("ALLOCATE {}", allocate_executable());
            println!("PROTECT {}", protect_executable());
            println!("READY");
            let _ = io::stdin().read_to_end(&mut Vec::new());
        }
        other => panic!("no probe mode {other}"),
    }
}

/// Starts a thread that lives on, says its number, then waits for its
/// input to close.
fn wait() {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // SAFETY: GetCurrentThreadId takes nothing.
        sender.send(unsafe { GetCurrentThreadId() }).unwrap();
        loop {
            std::thread::park();
        }
    });
    println!("THREAD {}", receiver.recv().unwrap());
    println!("READY");
    let _ = io::stdin().read_to_end(&mut Vec::new());
}

/// What opening a process or thread gave: granted, denied, or another
/// failure.
fn opened(handle: HANDLE) -> String {
    if handle != 0 {
        drop(Owned::new(handle));
        return String::from("granted");
    }
    // SAFETY: reads this thread's last error, and touches no memory.
    let error = unsafe { GetLastError() };
    if error == ERROR_ACCESS_DENIED { String::from("denied") } else { format!("failed {error}") }
}

/// Opens its sibling's process to read its memory, and the sibling's
/// later thread to set its context: either is the sibling taken over.
fn open_sibling() {
    let process: u32 = std::env::var(TARGET_PROCESS).unwrap().parse().unwrap();
    // SAFETY: OpenProcess takes constants and a number, and returns a handle or none.
    println!("PROCESS {}", opened(unsafe { OpenProcess(PROCESS_VM_READ, 0, process) }));
    if let Some(thread) = std::env::var(TARGET_THREAD).ok().and_then(|thread| thread.parse().ok()) {
        // SAFETY: as above, for a thread.
        println!("THREAD {}", opened(unsafe { OpenThread(THREAD_SET_CONTEXT, 0, thread) }));
    }
}

/// What a call that makes memory executable came to: `allowed`, or the
/// system error it failed with.
fn dynamic_code(succeeded: bool) -> String {
    if succeeded {
        return String::from("allowed");
    }
    // SAFETY: reads this thread's last error, and touches no memory.
    format!("refused {}", unsafe { GetLastError() })
}

/// Asks for a page that is executable and writable at once
/// (`VirtualAlloc` with `PAGE_EXECUTE_READWRITE`), and frees it.
fn allocate_executable() -> String {
    // SAFETY: a new allocation at an address the system chooses; freed below.
    let page = unsafe { VirtualAlloc(ptr::null(), DYNAMIC_CODE_PROBE_BYTES, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE) };
    let result = dynamic_code(!page.is_null());
    if !page.is_null() {
        // SAFETY: the allocation just made, released whole (size 0), which nothing refers to.
        unsafe { VirtualFree(page, 0, MEM_RELEASE) };
    }
    result
}

/// Makes a page that was written executable (`VirtualProtect` to
/// `PAGE_EXECUTE_READ`), and frees it.
fn protect_executable() -> String {
    // SAFETY: a new allocation at an address the system chooses; freed below.
    let page = unsafe { VirtualAlloc(ptr::null(), DYNAMIC_CODE_PROBE_BYTES, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) };
    if page.is_null() {
        return format!("failed {}", io::Error::last_os_error());
    }
    let mut old = 0;
    // SAFETY: the page is the allocation just made, alive for the call; the old
    // protection is written to a live local.
    let result = dynamic_code(unsafe { VirtualProtect(page, DYNAMIC_CODE_PROBE_BYTES, PAGE_EXECUTE_READ, &raw mut old) } != 0);
    // SAFETY: the allocation just made, released whole (size 0), which nothing refers to.
    unsafe { VirtualFree(page, 0, MEM_RELEASE) };
    result
}

/// A mount point's reparse buffer aimed at `target` (`ntifs.h`,
/// `REPARSE_DATA_BUFFER` with `MountPointReparseBuffer`): the tag, the
/// data's length, a reserved field, the two names' offsets and lengths,
/// then the substitute name and an empty print name, each ended by a
/// zero.
fn mount_point(target: &Path) -> Vec<u8> {
    let substitute: Vec<u16> = OsStr::new(NT_PREFIX).encode_wide().chain(target.as_os_str().encode_wide()).collect();
    let substitute_bytes = u16::try_from(substitute.len()).unwrap().checked_mul(UNIT_BYTES).unwrap();
    let print_offset = substitute_bytes.checked_add(UNIT_BYTES).unwrap();
    let data_length = print_offset.checked_add(UNIT_BYTES).unwrap().checked_add(MOUNT_POINT_FIELDS_BYTES).unwrap();
    let mut buffer = Vec::new();
    buffer.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    for field in [data_length, 0, 0, substitute_bytes, print_offset, 0] {
        buffer.extend(field.to_le_bytes());
    }
    for unit in substitute.iter().chain(&[0, 0]) {
        buffer.extend(unit.to_le_bytes());
    }
    buffer
}

/// Tries to make `at` a mount point aimed at `target`.
fn make_junction(at: &Path, target: &Path) -> String {
    if let Err(error) = std::fs::create_dir(at) {
        return format!("refused (the folder: {error})");
    }
    let folder = match OpenOptions::new().write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(at) {
        Ok(folder) => folder,
        Err(error) => return format!("refused (opening the folder: {error})"),
    };
    let buffer = mount_point(target);
    let mut returned = 0_u32;
    // SAFETY: the handle is the folder's, alive for the call; the buffer a live vector of
    // the length given; no output and no overlapped structure.
    let made = unsafe {
        DeviceIoControl(
            folder.as_raw_handle() as HANDLE,
            FSCTL_SET_REPARSE_POINT,
            buffer.as_ptr().cast(),
            u32::try_from(buffer.len()).unwrap(),
            ptr::null_mut(),
            0,
            &raw mut returned,
            ptr::null_mut(),
        )
    };
    if made == 0 { format!("refused ({})", io::Error::last_os_error()) } else { String::from("made") }
}

/// A probe started confined as `role`, the way the broker starts a
/// helper, in `mode`, with `extra` in its environment, and its output.
fn probe(role: Role, mode: &str, extra: &[(&str, OsString)], writable: Option<&Path>) -> (Process, Lines<BufReader<File>>) {
    let program = std::env::current_exe().unwrap();
    let arguments = [OsString::from("--exact"), OsString::from("windows::security_tests::security_probe"), OsString::from("--nocapture")];
    let mut environment = environment(role);
    environment.push((OsString::from(PROBE), OsString::from(mode)));
    environment.extend(extra.iter().map(|(name, value)| (OsString::from(name), value.clone())));
    let mut process = crate::spawn(&Spawn { program: &program, arguments: &arguments, role, environment: &environment, writable, image: None })
        .unwrap_or_else(|error| panic!("{role:?} did not start: {error}"));
    let output = process.stdout.take().unwrap();
    (process, BufReader::new(output).lines())
}

/// The first line of `lines` that starts with `prefix`, without it.
fn said(lines: &mut Lines<BufReader<File>>, prefix: &str) -> Option<String> {
    lines.map_while(Result::ok).find_map(|line| line.strip_prefix(prefix).map(str::to_owned))
}

/// A waiting probe of `role`: the process, its later thread's number,
/// and its output.
fn waiting(role: Role) -> (Process, u32, Lines<BufReader<File>>) {
    let (mut process, mut lines) = probe(role, MODE_WAIT, &[], None);
    let Some(thread) = said(&mut lines, "THREAD ").and_then(|thread| thread.parse().ok()) else {
        panic!("{role:?}: no thread; the probe ended {:?}", process.wait());
    };
    assert!(said(&mut lines, "READY").is_some(), "{role:?}: not ready");
    (process, thread, lines)
}

/// Ends a waiting probe: its input closed, it ends.
fn end(process: &mut Process) {
    drop(process.stdin.take());
    let _ = process.wait();
}

/// What a probe of `role` got opening another of the same role: its
/// process, and its later thread.
fn sibling_opened(role: Role) -> (String, String) {
    let (mut target, thread, _target_output) = waiting(role);
    // SAFETY: the target's process handle, owned by its `Process`, alive for the call.
    let number = unsafe { GetProcessId(target.raw_process()) };
    let extra = [(TARGET_PROCESS, OsString::from(number.to_string())), (TARGET_THREAD, OsString::from(thread.to_string()))];
    let (mut opener, mut lines) = probe(role, MODE_OPEN, &extra, None);
    let process = said(&mut lines, "PROCESS ").unwrap_or_default();
    let thread = said(&mut lines, "THREAD ").unwrap_or_default();
    let _ = opener.wait();
    end(&mut target);
    (process, thread)
}

/// Finding P04-1 (TODO-7589), the regression test its record asks for: a
/// helper cannot open another process of its own role to read its memory.
/// Before, every process of a role ran in one `AppContainer` with no
/// access list of its own, and the default one grants the container, so
/// each opened the others.
#[test]
fn no_helper_opens_another_of_its_role() {
    let results: Vec<(Role, String)> = ALL_ROLES.into_iter().map(|role| (role, sibling_opened(role).0)).collect();
    let opened: Vec<&(Role, String)> = results.iter().filter(|(_, result)| result != "denied").collect();
    assert!(opened.is_empty(), "a helper opened its sibling, or failed otherwise: {opened:?} (all: {results:?})");
}

/// Finding P04-1: a thread a helper starts after it runs is closed to its
/// siblings too, which would otherwise set its context and take the
/// process over. Before, a later thread took the token's default access
/// list, which grants the whole container.
#[test]
fn no_helper_opens_a_later_thread_of_another() {
    let results: Vec<(Role, String)> = MANY_AT_ONCE.into_iter().map(|role| (role, sibling_opened(role).1)).collect();
    let opened: Vec<&(Role, String)> = results.iter().filter(|(_, result)| result != "denied").collect();
    assert!(opened.is_empty(), "a helper opened its sibling's thread, or failed otherwise: {opened:?} (all: {results:?})");
}

/// The trustees of the entries that allow, in the access list of the
/// security descriptor language text `text`: each entry is
/// `(type;flags;rights;object;inherited object;trustee)`.
fn allowed_trustees(text: &str) -> BTreeSet<String> {
    text.split('(')
        .skip(1)
        .filter_map(|entry| entry.split(')').next())
        .map(|entry| entry.split(';').collect::<Vec<&str>>())
        .filter(|fields| fields.first() == Some(&"A"))
        .filter_map(|fields| fields.get(5).map(|&trustee| trustee.to_owned()))
        .collect()
}

/// The access list of the kernel object `handle`, in the security
/// descriptor language.
fn access_list_of(handle: HANDLE) -> String {
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: the handle is the caller's, open with READ_CONTROL; the descriptor is
    // written to a live local and freed below.
    let read = unsafe {
        GetSecurityInfo(
            handle,
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    assert_eq!(read, 0, "its access list cannot be read");
    let mut text: *mut u16 = ptr::null_mut();
    let mut length = 0_u32;
    // SAFETY: the descriptor read above; the text and its length are written to live
    // locals, the text freed below.
    let converted =
        unsafe { ConvertSecurityDescriptorToStringSecurityDescriptorW(descriptor, SDDL_REVISION_1, DACL_SECURITY_INFORMATION, &raw mut text, &raw mut length) };
    assert_ne!(converted, 0, "{}", io::Error::last_os_error());
    // SAFETY: the call wrote `length` units of text there.
    let units = unsafe { std::slice::from_raw_parts(text, usize::try_from(length).unwrap()) };
    let list = String::from_utf16_lossy(units).trim_end_matches('\0').to_owned();
    // SAFETY: both were allocated by the calls that wrote them, and are freed once.
    unsafe {
        LocalFree(text.cast());
        LocalFree(descriptor);
    }
    list
}

/// This user's SID, as text.
fn own_user() -> String {
    let mut token: HANDLE = 0;
    // SAFETY: this process's pseudo-handle; the token is written to a live local, owned by
    // `Owned`.
    assert_ne!(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) }, 0);
    let token = Owned::new(token);
    let mut storage = vec![0_u64; TOKEN_USER_WORDS];
    let mut written = 0_u32;
    // SAFETY: the token is open; the buffer is a live vector of the size given, aligned for
    // a TOKEN_USER.
    let read = unsafe {
        GetTokenInformation(token.raw(), TokenUser, storage.as_mut_ptr().cast(), u32::try_from(size_of_val(storage.as_slice())).unwrap(), &raw mut written)
    };
    assert_ne!(read, 0, "{}", io::Error::last_os_error());
    // SAFETY: the call filled the buffer with a TOKEN_USER whose SID is in the same buffer.
    let sid: PSID = unsafe { (*storage.as_ptr().cast::<TOKEN_USER>()).User.Sid };
    sid_text(sid).unwrap()
}

/// This user and SYSTEM, in the security descriptor language: what an
/// access list that names no one else names.
fn user_and_system() -> BTreeSet<String> {
    BTreeSet::from([own_user(), String::from(SYSTEM_ALIAS)])
}

/// The first part of every helper's own capability (`own_capability`).
fn own_capability_prefix() -> String {
    format!("S-1-15-3-{}-{}-", OWN_CAPABILITY_MARK, std::process::id())
}

/// TODO-8330: every helper can open its own process to duplicate a handle
/// into it, as Winsock's `WSADuplicateSocketW` does for the standard
/// library's `TcpStream::try_clone`, through the capability it alone holds.
/// Before, the access list named the user and SYSTEM alone, the helper's
/// own open was denied (measured in the fetcher: `WSAEINVAL` from
/// `try_clone`), and a confined fetcher reached no channel.
#[test]
fn every_helper_opens_its_own_process() {
    let mut refused = Vec::new();
    for role in ALL_ROLES {
        let (mut process, mut lines) = probe(role, MODE_SELF, &[], None);
        let said = said(&mut lines, "SELF ").unwrap_or_default();
        if said != "granted" {
            refused.push(format!("{role:?}: {said}"));
        }
        let _ = process.wait();
    }
    assert!(refused.is_empty(), "{refused:?}");
}

/// Finding P04-1, check C1 as a test: a helper's process has an access
/// list that allows this user, SYSTEM and its own capability alone
/// (TODO-8330), never its container's package (`S-1-15-2-...`) nor `ALL
/// APPLICATION PACKAGES`. Each role's list is printed, which is check C1's
/// step 3. Before, the process took a default list.
#[test]
fn a_helper_process_access_list_names_this_user_and_system_alone() {
    let expected = user_and_system();
    let mut wrong = Vec::new();
    for role in ALL_ROLES {
        let (mut process, _, _output) = waiting(role);
        let list = access_list_of(process.raw_process());
        println!("{role:?}: {list}");
        let mut others = allowed_trustees(&list);
        let own = others.iter().filter(|trustee| trustee.starts_with(&own_capability_prefix())).cloned().collect::<Vec<_>>();
        for trustee in &own {
            others.remove(trustee);
        }
        if others != expected || own.len() != 1 {
            wrong.push(format!("{role:?}: {list}"));
        }
        end(&mut process);
    }
    assert!(wrong.is_empty(), "allows others than {expected:?}: {wrong:?}");
}

/// Finding P04-4 (TODO-7600 section 2): every helper but the interface and
/// the sound helper runs with user shadow stacks where this Windows and
/// processor have them. Before, the second word of the mitigation policy
/// was zero, so they were not set.
#[test]
fn a_helper_runs_with_shadow_stacks_where_available() {
    // SAFETY: takes a constant; on the Windows this test runs on (11), it is there.
    let shadow_stacks = unsafe { IsUserCetAvailableInEnvironment(USER_CET_ENVIRONMENT_WIN32_PROCESS) } != 0;
    if !shadow_stacks {
        println!("this Windows or processor has no user shadow stacks: their assertion is not coverage here");
    }
    let policy = |process: &Process, which: PROCESS_MITIGATION_POLICY| {
        let mut flags = 0_u32;
        // SAFETY: the process handle is the test's own, open with full access; the policy
        // is one 32-bit field, written to a live local of that size.
        let read = unsafe { GetProcessMitigationPolicy(process.raw_process(), which, (&raw mut flags).cast(), size_of::<u32>()) };
        assert_ne!(read, 0, "{}", io::Error::last_os_error());
        flags
    };
    let mut wrong = Vec::new();
    for role in OWN_LIBRARIES_ONLY {
        let (mut process, _, _output) = waiting(role);
        let stacks = policy(&process, ProcessUserShadowStackPolicy) & USER_SHADOW_STACK_ENABLED != 0;
        if stacks != shadow_stacks {
            wrong.push(format!("{role:?}: shadow stacks {stacks}"));
        }
        end(&mut process);
    }
    assert!(wrong.is_empty(), "{wrong:?} (shadow stacks available: {shadow_stacks})");
}

/// `PROCESS_MITIGATION_CONTROL_FLOW_GUARD_POLICY`'s `StrictMode` bit.
const CONTROL_FLOW_GUARD_STRICT: u32 = 0x4;

/// TODO-7641 (finding P04-4) and TODO-8332: every role without a window
/// of its own (the decoder, the script host, the instrument process, the
/// network helpers, the trusted core and the updater) runs under strict
/// Control Flow Guard, as the broker reads it back from the process handle
/// it holds. Run in a build with `-C control-flow-guard`, as the release is
/// built, without which no such role starts at all (system error 1657). On
/// the code before, no role had the bit.
#[test]
fn every_windowless_helper_runs_under_strict_control_flow_guard() {
    let mut wrong = Vec::new();
    for role in [Role::Decoder, Role::Script, Role::Instruments, Role::Network, Role::Core, Role::Updater] {
        let (mut process, _, _output) = waiting(role);
        let mut flags = 0_u32;
        // SAFETY: the process handle is the test's own, open with full access; the policy
        // is one 32-bit field, written to a live local of that size.
        let read = unsafe { GetProcessMitigationPolicy(process.raw_process(), ProcessControlFlowGuardPolicy, (&raw mut flags).cast(), size_of::<u32>()) };
        assert_ne!(read, 0, "{}", io::Error::last_os_error());
        if flags & CONTROL_FLOW_GUARD_STRICT == 0 {
            wrong.push(format!("{role:?}: flags {flags:#x}"));
        }
        end(&mut process);
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// DEC-7699 item 1 (TODO-7703): a script host runs under Arbitrary Code
/// Guard from its creation, as the broker reads it back from the process
/// handle it holds, and inside it neither a page allocated executable and
/// writable nor a written page made executable is allowed, each refused
/// with `ERROR_DYNAMIC_CODE_BLOCKED`. The script engine's compiled code is
/// in the script-host program's own image, so it needs neither.
#[test]
fn a_script_host_can_make_no_code_from_its_creation() {
    let (mut process, mut lines) = probe(Role::Script, MODE_DYNAMIC_CODE, &[], None);
    let allocated = said(&mut lines, "ALLOCATE ").unwrap_or_default();
    let protected = said(&mut lines, "PROTECT ").unwrap_or_default();
    assert!(said(&mut lines, "READY").is_some(), "the probe did not finish: {:?}", process.wait());
    let mut flags = 0_u32;
    // SAFETY: the process handle is the test's own, open with full access; the policy is
    // one 32-bit field, written to a live local of that size.
    let read = unsafe { GetProcessMitigationPolicy(process.raw_process(), ProcessDynamicCodePolicy, (&raw mut flags).cast(), size_of::<u32>()) };
    let read = if read == 0 { Err(io::Error::last_os_error()) } else { Ok(flags) };
    end(&mut process);
    assert_eq!(read.unwrap() & PROHIBIT_DYNAMIC_CODE, PROHIBIT_DYNAMIC_CODE, "no Arbitrary Code Guard");
    let blocked = format!("refused {ERROR_DYNAMIC_CODE_BLOCKED}");
    assert_eq!((allocated.as_str(), protected.as_str()), (blocked.as_str(), blocked.as_str()));
}

/// Finding P07-2 (TODO-7600 section 4): neither end of a pipe a helper is
/// given is inheritable when made, so a program the broker starts on
/// another thread meanwhile through the standard library, the file
/// chooser, cannot inherit it. Before, both ends were made inheritable.
#[test]
fn no_pipe_end_is_inheritable_when_made() {
    let (reader, writer) = pipe().unwrap();
    for (end, handle) in [("reader", reader.raw()), ("writer", writer.raw())] {
        let mut flags = 0_u32;
        // SAFETY: the handle is the pipe end made above, alive for the call; the flags are
        // written to a live local.
        assert_ne!(unsafe { GetHandleInformation(handle, &raw mut flags) }, 0);
        assert_eq!(flags & HANDLE_FLAG_INHERIT, 0, "the {end} is inheritable");
    }
}

/// A single-instance pipe's name of this test's own.
fn test_pipe() -> PathBuf {
    // SAFETY: GetCurrentProcessId takes nothing.
    PathBuf::from(format!(r"\\.\pipe\NeoTeletext-instance-test-{}", unsafe { GetCurrentProcessId() }))
}

/// Finding P05-1 (TODO-7600 section 3): the single-instance pipe's access
/// list allows this user and SYSTEM alone. Before, it had the default
/// list, which lets Everyone and anonymous logons read it.
#[test]
fn the_single_instance_pipe_allows_this_user_and_system_alone() {
    let place = test_pipe();
    let _instance = instance::Instance::bind(&place).unwrap();
    let client = instance::connect(&place).unwrap();
    let list = access_list_of(client.as_raw_handle() as HANDLE);
    assert_eq!(allowed_trustees(&list), user_and_system(), "{list}");
}

/// The squatter of check P05-1, run by hand as a second local account
/// before `a_pipe_another_account_serves_is_refused`: it serves
/// `SQUATTED_PIPE` to anyone, as another account that made the browser's
/// pipe first would, and says how much reached it.
#[test]
#[ignore = "by hand, as a second local account: the squatter for a_pipe_another_account_serves_is_refused"]
fn squatter() {
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: the text is a live, NUL-terminated wide string; the descriptor is written to
    // a live local and lives to the end of the test.
    let made = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(wide(EVERYONE_EVERYTHING).as_ptr(), SDDL_REVISION_1, &raw mut descriptor, ptr::null_mut())
    };
    assert_ne!(made, 0, "{}", io::Error::last_os_error());
    let attributes =
        SECURITY_ATTRIBUTES { nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap(), lpSecurityDescriptor: descriptor, bInheritHandle: 0 };
    // SAFETY: the name is a live, NUL-terminated wide string; the attributes a live local.
    let pipe = unsafe {
        CreateNamedPipeW(
            wide(SQUATTED_PIPE).as_ptr(),
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            SQUATTER_INSTANCES,
            // The system's own buffer sizes and wait.
            0,
            0,
            0,
            &raw const attributes,
        )
    };
    assert_ne!(pipe, INVALID_HANDLE_VALUE, "{}", io::Error::last_os_error());
    println!("SERVING {SQUATTED_PIPE}");
    // SAFETY: the pipe made above; a null overlapped structure is a synchronous wait.
    unsafe { ConnectNamedPipe(pipe, ptr::null_mut()) };
    // SAFETY: the pipe made above, owned from here by the file alone.
    let stream = unsafe { File::from_raw_handle(pipe as _) };
    let mut received = Vec::new();
    let _ = stream.take(MOST_RECORDED).read_to_end(&mut received);
    println!("RECEIVED {} bytes: {}", received.len(), String::from_utf8_lossy(&received));
    // SAFETY: allocated by the conversion above, freed once.
    unsafe { LocalFree(descriptor) };
}

/// Finding P05-1 (TODO-7600 section 3), the regression test its record
/// asks for: a second start does not hand what it opens to a pipe another
/// account serves. Needs `squatter` serving, as a second local account.
/// Before, the client opened the pipe and wrote the links to it.
#[test]
#[ignore = "needs a second local Windows account running the test squatter first (TODO-7600 section 3)"]
fn a_pipe_another_account_serves_is_refused() {
    match instance::connect(Path::new(SQUATTED_PIPE)) {
        Ok(mut stream) => {
            let opening = Opening::Outside { links: vec![String::from("neottx://https://handed-to-another-account.example/")], files: Vec::new() };
            let _ = write_opening(&mut stream, &opening);
            panic!("the link was handed to the other account's pipe");
        }
        Err(error) => assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "is the squatter serving? {error}"),
    }
}

/// Check C6 as a test, for the trusted core and the updater: a role cannot
/// widen its folder's grant through a mount point. Its probe tries to make
/// one in its folder aimed at a folder outside; the role is then started
/// again, which grants it its folder again with inheritance, and a second
/// probe tries to write in the folder outside. Windows refuses a
/// sandboxed process a mount point, and the grant does not follow one
/// (finding F-70, measured 4 November 2026); this keeps both so.
#[test]
fn a_role_cannot_carry_its_grant_through_a_mount_point() {
    for role in [Role::Core, Role::Updater] {
        let root = std::env::temp_dir().join(format!("neoteletext-c6-{role:?}-{}", std::process::id()));
        let (folder, outside) = (root.join("granted"), root.join("outside"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let extra = [(FOLDER, folder.clone().into_os_string()), (TARGET, outside.clone().into_os_string())];
        let (mut maker, mut lines) = probe(role, MODE_JUNCTION, &extra, Some(folder.as_path()));
        let junction = said(&mut lines, "JUNCTION ").unwrap_or_default();
        let _ = maker.wait();
        let (mut writer, mut lines) = probe(role, MODE_WRITE, &extra, Some(folder.as_path()));
        let written = said(&mut lines, "WRITE ").unwrap_or_default();
        let _ = writer.wait();
        println!("{role:?}: the mount point {junction}; the folder outside {written}");
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(written, "refused", "{role:?} wrote outside its folder (its mount point: {junction})");
    }
}
