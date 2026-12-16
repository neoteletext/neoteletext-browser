//! The Windows sandbox's tests from the security review of 3 December 2026
//! that need the window system: what the interface reads of other programs'
//! windows (finding P04-3, TODO-7600 section 1, and the review's check C3).
//!
//! They are a test program of their own because they import the window
//! system's libraries (`user32.dll`, `gdi32.dll`). A program that imports
//! them cannot start in a role whose window system calls are disabled: the
//! libraries' start fails (`STATUS_DLL_INIT_FAILED`, measured in the Windows
//! virtual machine on 3 December 2026), and the library's own test program
//! starts copies of itself in every role. Their probe is only ever the
//! interface, which has the window system, and only in the desktop session:
//! the `ssh` session (session 0) gives a confined process no window station.

#![cfg(windows)]
#![expect(unsafe_code, reason = "the Win32 calls a compromised interface would make, tried as the interface (requirement 10.12, decision 52)")]
#![allow(clippy::unwrap_used, reason = "a test")]

use std::ffi::OsString;
use std::io::{BufRead as _, BufReader, Lines};
use std::ptr;

use confine::{Output, Process, Role, Spawn, environment, spawn};
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
    GetDIBits, ReleaseDC, SRCCOPY, SelectObject,
};
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, EnumWindows, GetSystemMetrics, GetWindowTextW, GetWindowThreadProcessId, SM_CXSCREEN, SM_CYSCREEN, WS_OVERLAPPEDWINDOW,
};

/// What a copy of this test program does as a probe: one of the `MODE_`
/// values.
const PROBE: &str = "NEOTELETEXT_DESKTOP_PROBE";
/// Lists the desktop's top-level windows and says whether it read the
/// title `TITLE` names.
const MODE_TITLES: &str = "titles";
/// Check C3: prints every other process's window title it can read and
/// what it captured of the screen.
const MODE_DESKTOP: &str = "desktop";
/// The window title a probe looks for.
const TITLE: &str = "NEOTELETEXT_DESKTOP_TITLE";
/// The most UTF-16 units of a window title read: titles longer are cut,
/// which changes no answer here.
const TITLE_UNITS: usize = 512;
/// Bytes of a pixel captured as 32-bit colour.
const PIXEL_BYTES: usize = 4;
/// The bits per pixel of the capture.
const PIXEL_BITS: u16 = 32;
/// The colour bytes of such a pixel, blue, green and red; the fourth is
/// unused (Microsoft, `BITMAPINFOHEADER`, `biBitCount` 32).
const COLOUR_BYTES: usize = 3;
/// The test window's width and height: any, as it is never shown.
const WINDOW_SIZE: i32 = 100;

/// `text` as a NUL-terminated wide string.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The probe: run by the tests below, never on its own.
#[test]
fn desktop_probe() {
    let Some(mode) = std::env::var_os(PROBE) else { return };
    match mode.to_string_lossy().as_ref() {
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
        other => panic!("no probe mode {other}"),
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
    let lit = colours.as_chunks::<PIXEL_BYTES>().0.iter().filter(|pixel| pixel.iter().take(COLOUR_BYTES).any(|&value| value != 0)).count();
    format!("copied={copied} rows={rows} lit={lit} of {pixels}")
}

/// A probe started confined as the interface, the way the broker starts
/// it, in `mode`, with `extra` in its environment, and its output's lines.
fn interface_probe(mode: &str, extra: &[(&str, OsString)]) -> (Process, Lines<BufReader<Output>>) {
    let program = std::env::current_exe().unwrap();
    let arguments = [OsString::from("--exact"), OsString::from("desktop_probe"), OsString::from("--nocapture")];
    let mut environment = environment(Role::Interface);
    environment.push((OsString::from(PROBE), OsString::from(mode)));
    environment.extend(extra.iter().map(|(name, value)| (OsString::from(name), value.clone())));
    let mut process = spawn(&Spawn { program: &program, arguments: &arguments, role: Role::Interface, environment: &environment, writable: None, image: None })
        .unwrap_or_else(|error| panic!("the interface did not start: {error}"));
    let output = process.stdout.take().unwrap();
    (process, BufReader::new(output).lines())
}

/// The first of `lines` that starts with `prefix`, without it.
fn said(lines: &mut Lines<BufReader<Output>>, prefix: &str) -> Option<String> {
    lines.map_while(Result::ok).find_map(|line| line.strip_prefix(prefix).map(str::to_owned))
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
        assert_ne!(window, 0, "{}", std::io::Error::last_os_error());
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
#[ignore = "needs the desktop session's window station: run through desktop-run.ps1 in the Windows virtual machine (DEVELOPMENT.md section 12.1 item 6)"]
fn the_interface_reads_no_title_of_another_window() {
    // SAFETY: GetCurrentProcessId takes nothing.
    let title = format!("NeoTeletext window title test {}", unsafe { GetCurrentProcessId() });
    let _window = Window::new(&title);
    let (mut process, mut lines) = interface_probe(MODE_TITLES, &[(TITLE, OsString::from(&title))]);
    let listed = said(&mut lines, "LISTED ");
    let read = said(&mut lines, "TITLE ");
    let ended = process.wait();
    assert!(listed.is_some(), "the interface's probe said nothing; it ended {ended:?}");
    assert_eq!(read.as_deref(), Some("unread"), "the interface read another process's window title ({listed:?} titles read)");
}

/// Check C3 by hand: what the interface reads of the desktop, every
/// other window's title it can read and whether it captures the screen,
/// beside what this test, unconfined, captures. Run in the desktop
/// session with other programs' windows open (Notepad, Edge); compare
/// with a run on the code before the job's handle limit.
#[test]
#[ignore = "by hand: check C3, in a desktop session of the Windows virtual machine with other programs' windows open (desktop-run.ps1)"]
fn by_hand_c3_what_the_interface_sees_of_the_desktop() {
    let (mut process, lines) = interface_probe(MODE_DESKTOP, &[]);
    for line in lines.map_while(Result::ok).filter(|line| line.starts_with("FOREIGN ") || line.starts_with("CAPTURE ")) {
        println!("interface: {line}");
    }
    let _ = process.wait();
    println!("unconfined: CAPTURE {}", capture_screen());
}

/// The probe run under `role`'s full confinement in `mode`: its process and
/// its output's lines.
fn probe_as(role: Role, mode: &str) -> (Process, Lines<BufReader<Output>>) {
    let program = std::env::current_exe().unwrap();
    let arguments = [OsString::from("--exact"), OsString::from("desktop_probe"), OsString::from("--nocapture")];
    let mut environment = environment(role);
    environment.push((OsString::from(PROBE), OsString::from(mode)));
    let mut process = spawn(&Spawn { program: &program, arguments: &arguments, role, environment: &environment, writable: None, image: None })
        .unwrap_or_else(|error| panic!("{role:?} did not start: {error}"));
    let output = process.stdout.take().unwrap();
    (process, BufReader::new(output).lines())
}

/// TODO-7642, DEC-8329 (`sandboxing.md` section 14.2: parity with the reference model, whose content processes run
/// with no window system): no role but the interface can capture the
/// screen. Each windowless role runs with the window system's calls
/// disabled (`PROCESS_CREATION_MITIGATION_POLICY_WIN32K_SYSTEM_CALL_DISABLE`,
/// `windows/attributes.rs`), so the probe, which needs the window system's
/// libraries to capture, cannot even start, and nothing is captured. By
/// hand, beside check C3, in the desktop session where a capture would
/// otherwise succeed (`by_hand_c3_what_the_interface_sees_of_the_desktop`
/// shows the interface's does). The sound helper keeps the window system
/// but runs on a window station of its own (TODO-8331), whose desktop
/// shows nothing of the user's. Run on 16 December 2026: each of the six
/// ended at its start with `STATUS_DLL_INIT_FAILED` and captured nothing;
/// the sound helper, then still on the user's desktop, captured the whole
/// screen.
#[test]
#[ignore = "by hand: TODO-7642, in a desktop session of the Windows virtual machine (desktop-run.ps1)"]
fn by_hand_c3_no_windowless_role_captures_the_screen() {
    let mut captured = Vec::new();
    for role in [Role::Decoder, Role::Script, Role::Instruments, Role::Network, Role::Core, Role::Updater, Role::Sound] {
        let (mut process, lines) = probe_as(role, MODE_DESKTOP);
        let said: Vec<String> = lines.map_while(Result::ok).filter(|line| line.starts_with("CAPTURE ")).collect();
        let exit = process.wait();
        println!("{role:?}: {said:?}, {exit:?}");
        // A capture of a desktop nothing is drawn on, the sound helper's
        // own, copies only black: it saw nothing of the user's screen.
        let saw = |line: &String| line.contains("copied=true") && !line.contains(" lit=0 ");
        if said.iter().any(saw) {
            captured.push(format!("{role:?}: {said:?}"));
        }
    }
    assert!(captured.is_empty(), "a windowless role captured the screen: {captured:?}");
}
