//! The Windows sandbox's tests from the security review of 3 December 2026,
//! group C (TODO-7589, TODO-7600), with the by-hand checks C1, C3 and C6
//! of its report on the macOS and Windows sandboxes as tests to run. They
//! use only what the code before the fixes already had, so this file and
//! its one `mod` line copy onto that code, where each regression test
//! fails. Each starts a copy of this test program, confined as a helper
//! is, as its probe (`security_probe`).

#![expect(unsafe_code, reason = "the Win32 calls a compromised helper would make, tried as a helper (requirement 10.12, decision 52)")]
#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]

use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, Lines, Read as _};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _};
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Foundation::{
    BOOL, ERROR_ACCESS_DENIED, GetHandleInformation, GetLastError, HANDLE, HANDLE_FLAG_INHERIT, HWND, LPARAM, LocalFree, PSID,
};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
    GetDIBits, ReleaseDC, SRCCOPY, SelectObject,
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
use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT};
use windows_sys::Win32::System::SystemInformation::{IsUserCetAvailableInEnvironment, USER_CET_ENVIRONMENT_WIN32_PROCESS};
use windows_sys::Win32::System::SystemServices::IO_REPARSE_TAG_MOUNT_POINT;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, GetProcessId, GetProcessMitigationPolicy, OpenProcess, OpenProcessToken, OpenThread,
    PROCESS_MITIGATION_POLICY, PROCESS_VM_READ, ProcessControlFlowGuardPolicy, ProcessUserShadowStackPolicy, THREAD_SET_CONTEXT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, EnumWindows, GetSystemMetrics, GetWindowTextW, GetWindowThreadProcessId, SM_CXSCREEN, SM_CYSCREEN, WS_OVERLAPPEDWINDOW,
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
/// The roles that load no library of another's, which get strict Control
/// Flow Guard (finding P04-4): all but the interface and the sound helper.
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
/// Lists the desktop's top-level windows and says whether it read the
/// title `TITLE` names.
const MODE_TITLES: &str = "titles";
/// Check C3: prints every other process's window title it can read and
/// what it captured of the screen.
const MODE_DESKTOP: &str = "desktop";
/// Check C6: makes a mount point in `FOLDER` aimed at `TARGET`.
const MODE_JUNCTION: &str = "junction";
/// Check C6: writes a file in `TARGET`.
const MODE_WRITE: &str = "write";
/// The process a probe opens.
const TARGET_PROCESS: &str = "NEOTELETEXT_SECURITY_TARGET_PROCESS";
/// The thread a probe opens.
const TARGET_THREAD: &str = "NEOTELETEXT_SECURITY_TARGET_THREAD";
/// The window title a probe looks for.
const TITLE: &str = "NEOTELETEXT_SECURITY_TITLE";
/// The folder a probe may write, its role's grant.
const FOLDER: &str = "NEOTELETEXT_SECURITY_FOLDER";
/// A folder outside every grant, standing for the user's documents.
const TARGET: &str = "NEOTELETEXT_SECURITY_TARGET";
/// The mount point a C6 probe tries to make in its folder.
const JUNCTION: &str = "junction";
/// The file a C6 probe tries to write.
const WRITTEN: &str = "written-by-a-container.txt";

/// `PROCESS_MITIGATION_CONTROL_FLOW_GUARD_POLICY`'s `StrictMode`, its third
/// bit field (`winnt.h`: `EnableControlFlowGuard : 1`,
/// `EnableExportSuppression : 1`, `StrictMode : 1`).
const CONTROL_FLOW_GUARD_STRICT_MODE: u32 = 1 << 2;
/// `PROCESS_MITIGATION_USER_SHADOW_STACK_POLICY`'s `EnableUserShadowStack`,
/// its first bit field (`winnt.h`).
const USER_SHADOW_STACK_ENABLED: u32 = 1;
/// Room for what `GetTokenInformation(TokenUser)` writes, in 64-bit words,
/// aligned for it: a `TOKEN_USER` and the longest SID (68 bytes,
/// `SECURITY_MAX_SID_SIZE` in `winnt.h`), with room to spare.
const TOKEN_USER_WORDS: usize = 32;
/// The most UTF-16 units of a window title read: titles longer are cut,
/// which changes no answer here.
const TITLE_UNITS: usize = 512;
/// Bytes in one UTF-16 unit of a path in a reparse buffer.
const UNIT_BYTES: u16 = 2;
/// The mount point buffer's four 16-bit fields before its path buffer
/// (`ntifs.h`, `REPARSE_DATA_BUFFER.MountPointReparseBuffer`).
const MOUNT_POINT_FIELDS_BYTES: u16 = 8;
/// The namespace prefix of a mount point's substitute name (Microsoft,
/// "Reparse Point Tags", `IO_REPARSE_TAG_MOUNT_POINT`).
const NT_PREFIX: &str = r"\??\";
/// Bytes of a pixel captured as 32-bit colour.
const PIXEL_BYTES: usize = 4;
/// The bits per pixel of the capture.
const PIXEL_BITS: u16 = 32;
/// The colour bytes of such a pixel, blue, green and red; the fourth is
/// unused (Microsoft, `BITMAPINFOHEADER`, `biBitCount` 32).
const COLOUR_BYTES: usize = 3;
/// The test window's width and height: any, as it is never shown.
const WINDOW_SIZE: i32 = 100;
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
        MODE_TITLES => {
            let wanted = std::env::var(TITLE).unwrap_or_default();
            let titles = foreign_titles();
            println!("LISTED {}", titles.len());
            println!("TITLE {}", if titles.contains(&wanted) { "read" } else { "unread" });
        }
        MODE_DESKTOP => {
            for title in foreign_titles() {
                println!("FOREIGN {title}");
            }
            println!("CAPTURE {}", capture_screen());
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
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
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

/// Collects into the `Vec<String>` `titles` names the title of each
/// top-level window of another process that can be read.
unsafe extern "system" fn each_window(window: HWND, titles: LPARAM) -> BOOL {
    let mut process = 0_u32;
    // SAFETY: the window is the one EnumWindows names; the number is written to a live local.
    unsafe { GetWindowThreadProcessId(window, &raw mut process) };
    // SAFETY: GetCurrentProcessId takes nothing.
    if process == unsafe { GetCurrentProcessId() } {
        return 1;
    }
    let mut title = vec![0_u16; TITLE_UNITS];
    // SAFETY: the buffer is a live vector of the length given.
    let read = unsafe { GetWindowTextW(window, title.as_mut_ptr(), i32::try_from(title.len()).unwrap()) };
    if let Ok(read) = usize::try_from(read)
        && read > 0
    {
        title.truncate(read);
        // SAFETY: `titles` is the address `foreign_titles` passed, of its vector, which
        // outlives the enumeration and is used by nothing else meanwhile.
        let titles = unsafe { &mut *ptr::with_exposed_provenance_mut::<Vec<String>>(titles.cast_unsigned()) };
        titles.push(String::from_utf16_lossy(&title));
    }
    1
}

/// The titles of other processes' top-level windows this process can read.
fn foreign_titles() -> Vec<String> {
    let mut titles: Vec<String> = Vec::new();
    let address = (&raw mut titles).expose_provenance().cast_signed();
    // SAFETY: the callback reads only the vector whose address it is given, alive to the
    // end of the call.
    unsafe { EnumWindows(Some(each_window), address) };
    titles
}

/// Captures the primary screen into memory, as a compromised interface
/// would, and says how many of its pixels are not black.
fn capture_screen() -> String {
    // SAFETY: the metrics take constants.
    let (width, height) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    // SAFETY: the screen's device context, released below.
    let screen = unsafe { GetDC(0) };
    if screen == 0 {
        return String::from("no-screen");
    }
    // SAFETY: a memory context and bitmap compatible with the screen's, each deleted below.
    let (memory, bitmap) = unsafe { (CreateCompatibleDC(screen), CreateCompatibleBitmap(screen, width, height)) };
    // SAFETY: the bitmap made above, put into the memory context made above.
    let previous = unsafe { SelectObject(memory, bitmap) };
    // SAFETY: both contexts are live; the rectangle is the screen's.
    let copied = unsafe { BitBlt(memory, 0, 0, width, height, screen, 0, 0, SRCCOPY | CAPTUREBLT) } != 0;
    let pixels = usize::try_from(width).unwrap().checked_mul(usize::try_from(height).unwrap()).unwrap();
    let mut colours = vec![0_u8; pixels.checked_mul(PIXEL_BYTES).unwrap()];
    // SAFETY: an all-zero BITMAPINFO is a valid value of a plain C struct.
    let mut format: BITMAPINFO = unsafe { std::mem::zeroed() };
    format.bmiHeader = BITMAPINFOHEADER {
        biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap(),
        biWidth: width,
        // Negative: rows from the top.
        biHeight: height.checked_neg().unwrap(),
        biPlanes: 1,
        biBitCount: PIXEL_BITS,
        biCompression: BI_RGB,
        biSizeImage: 0,
        biXPelsPerMeter: 0,
        biYPelsPerMeter: 0,
        biClrUsed: 0,
        biClrImportant: 0,
    };
    // SAFETY: the bitmap is no longer selected once the old object is put back; the buffer
    // holds every row of 32-bit pixels asked for.
    let rows = unsafe {
        SelectObject(memory, previous);
        GetDIBits(memory, bitmap, 0, u32::try_from(height).unwrap(), colours.as_mut_ptr().cast(), &raw mut format, DIB_RGB_COLORS)
    };
    // SAFETY: each made above, freed once.
    unsafe {
        DeleteObject(bitmap);
        DeleteDC(memory);
        ReleaseDC(0, screen);
    }
    let lit = colours.chunks_exact(PIXEL_BYTES).filter(|pixel| pixel.iter().take(COLOUR_BYTES).any(|&value| value != 0)).count();
    format!("copied={copied} rows={rows} lit={lit} of {pixels}")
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
    let mut process = crate::spawn(&Spawn { program: &program, arguments: &arguments, role, environment: &environment, writable })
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
    let (process, mut lines) = probe(role, MODE_WAIT, &[], None);
    let thread = said(&mut lines, "THREAD ").and_then(|thread| thread.parse().ok()).unwrap_or_else(|| panic!("{role:?}: no thread"));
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

/// Finding P04-1, check C1 as a test: a helper's process has an access
/// list that allows this user and SYSTEM alone, never its container's
/// package (`S-1-15-2-...`) nor `ALL APPLICATION PACKAGES`. Each role's
/// list is printed, which is check C1's step 3. Before, the process took
/// a default list.
#[test]
fn a_helper_process_access_list_names_this_user_and_system_alone() {
    let expected = user_and_system();
    let mut wrong = Vec::new();
    for role in ALL_ROLES {
        let (mut process, _, _output) = waiting(role);
        let list = access_list_of(process.raw_process());
        println!("{role:?}: {list}");
        if allowed_trustees(&list) != expected {
            wrong.push(format!("{role:?}: {list}"));
        }
        end(&mut process);
    }
    assert!(wrong.is_empty(), "allows others than {expected:?}: {wrong:?}");
}

/// Finding P04-4 (TODO-7600 section 2): every helper but the interface and
/// the sound helper runs with strict Control Flow Guard, and with user
/// shadow stacks where this Windows and processor have them. Before, the
/// second word of the mitigation policy was zero, so neither was set.
#[test]
fn a_helper_runs_with_strict_control_flow_guard_and_shadow_stacks_where_available() {
    // SAFETY: takes a constant; on the Windows this test runs on (11), it is there.
    let shadow_stacks = unsafe { IsUserCetAvailableInEnvironment(USER_CET_ENVIRONMENT_WIN32_PROCESS) } != 0;
    if !shadow_stacks {
        println!("this Windows or processor has no user shadow stacks: their assertion is not coverage here");
    }
    let policy = |process: &Process, which: PROCESS_MITIGATION_POLICY| {
        let mut flags = 0_u32;
        // SAFETY: the process handle is the test's own, open with full access; both policies
        // are one 32-bit field, written to a live local of that size.
        let read = unsafe { GetProcessMitigationPolicy(process.raw_process(), which, (&raw mut flags).cast(), size_of::<u32>()) };
        assert_ne!(read, 0, "{}", io::Error::last_os_error());
        flags
    };
    let mut wrong = Vec::new();
    for role in OWN_LIBRARIES_ONLY {
        let (mut process, _, _output) = waiting(role);
        let strict = policy(&process, ProcessControlFlowGuardPolicy) & CONTROL_FLOW_GUARD_STRICT_MODE != 0;
        let stacks = policy(&process, ProcessUserShadowStackPolicy) & USER_SHADOW_STACK_ENABLED != 0;
        if !strict || stacks != shadow_stacks {
            wrong.push(format!("{role:?}: strict Control Flow Guard {strict}, shadow stacks {stacks}"));
        }
        end(&mut process);
    }
    assert!(wrong.is_empty(), "{wrong:?} (shadow stacks available: {shadow_stacks})");
}

/// A top-level window of this test's own with `title`, destroyed when
/// dropped. It is never shown: listing windows finds hidden ones too.
struct Window(HWND);

impl Window {
    fn new(title: &str) -> Self {
        // SAFETY: the class is a system one; the names are live, NUL-terminated wide
        // strings; no parent, menu, instance or creation data.
        let window = unsafe {
            CreateWindowExW(0, wide("STATIC").as_ptr(), wide(title).as_ptr(), WS_OVERLAPPEDWINDOW, 0, 0, WINDOW_SIZE, WINDOW_SIZE, 0, 0, 0, ptr::null())
        };
        assert_ne!(window, 0, "{}", io::Error::last_os_error());
        Self(window)
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: the window this value made, on this thread, destroyed once.
        unsafe { DestroyWindow(self.0) };
    }
}

/// Finding P04-3 (TODO-7600 section 1): the interface cannot read the
/// title of another process's window. Before, its job left
/// `JOB_OBJECT_UILIMIT_HANDLES` off, and `GetWindowTextW` gave it every
/// title on the desktop.
#[test]
fn the_interface_reads_no_title_of_another_window() {
    // SAFETY: GetCurrentProcessId takes nothing.
    let title = format!("NeoTeletext window title test {}", unsafe { GetCurrentProcessId() });
    let _window = Window::new(&title);
    let (mut process, mut lines) = probe(Role::Interface, MODE_TITLES, &[(TITLE, OsString::from(&title))], None);
    let listed = said(&mut lines, "LISTED ").unwrap_or_default();
    let read = said(&mut lines, "TITLE ").unwrap_or_default();
    let _ = process.wait();
    assert_eq!(read, "unread", "the interface read another process's window title ({listed} titles read)");
}

/// Check C3 by hand: what the interface reads of the desktop, every
/// other window's title it can read and whether it captures the screen,
/// beside what this test, unconfined, captures. Run in the desktop
/// session with other programs' windows open (Notepad, Edge); compare
/// with a run on the code before the job's handle limit.
#[test]
#[ignore = "by hand: check C3, in a desktop session of the Windows virtual machine with other programs' windows open"]
fn by_hand_c3_what_the_interface_sees_of_the_desktop() {
    let (mut process, lines) = probe(Role::Interface, MODE_DESKTOP, &[], None);
    for line in lines.map_while(Result::ok).filter(|line| line.starts_with("FOREIGN ") || line.starts_with("CAPTURE ")) {
        println!("interface: {line}");
    }
    let _ = process.wait();
    println!("unconfined: CAPTURE {}", capture_screen());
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
