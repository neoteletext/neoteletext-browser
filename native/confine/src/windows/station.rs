//! The sound helper's own window station and desktop (TODO-8331, DEC-8329).
//!
//! The sound helper keeps the window system's calls, which Core Audio may
//! need, so on the user's desktop it could read the whole screen: measured
//! on 16 December 2026, its `BitBlt` from `GetDC(NULL)` copied every pixel
//! as an unconfined capture did (`tests/windows_desktop.rs`). The owner's
//! rule for screenshots is parity with the reference model (DEC-8329), whose
//! audio service runs on an alternate window station of its own
//! (`docs/sandboxing.md` section 14.2). So the sound helper starts on a
//! window station of its own, made unnamed by the broker, holding one
//! desktop: the screen it can read is that desktop's, on which nothing is
//! drawn. Its container alone is granted the two, at the low integrity an
//! `AppContainer` runs at, and the broker keeps its handles to both for as
//! long as the helper lives, since an unnamed window station ends with its
//! last handle.

#![expect(unsafe_code, reason = "the Win32 calls that make a window station and a desktop (requirement 10.12, decision 52)")]

use std::io;
use std::ptr;

use windows_sys::Win32::Foundation::{LocalFree, PSID};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, EXPLICIT_ACCESS_W, GRANT_ACCESS, GetSecurityInfo, NO_MULTIPLE_TRUSTEE, SDDL_REVISION_1,
    SE_WINDOW_OBJECT, SetEntriesInAclW, SetSecurityInfo, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    ACL, DACL_SECURITY_INFORMATION, GetSecurityDescriptorSacl, LABEL_SECURITY_INFORMATION, NO_INHERITANCE, PSECURITY_DESCRIPTOR,
};
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, CloseWindowStation, CreateDesktopW, CreateWindowStationW, GetProcessWindowStation, GetUserObjectInformationW, HDESK, HWINSTA,
    SetProcessWindowStation, UOI_NAME,
};

use super::handles::{ContainerSid, wide};

/// Full access, to the container the two objects are made for
/// (`GENERIC_ALL`).
const GENERIC_ALL: u32 = 0x1000_0000;
/// Every right of a window station (`WINSTA_ALL_ACCESS`, `winuser.h`) and
/// the standard rights (`STANDARD_RIGHTS_REQUIRED`), among them reading and
/// writing its access list and label, which `WINSTA_ALL_ACCESS` alone lacks.
const WINSTA_ALL_ACCESS: u32 = 0x37F | 0x000F_0000;
/// Every right of a desktop (`DESKTOP_ALL_ACCESS` less `DESKTOP_SWITCHDESKTOP`
/// and with the standard rights, as `winuser.h` defines the parts).
const DESKTOP_ALL_ACCESS: u32 = 0x01FF | 0x000F_0000;
/// A low mandatory label that keeps writes from below it out
/// (`SDDL`: no-write-up at low integrity), the level an `AppContainer` runs
/// at: without it the objects carry the broker's medium label and the
/// helper could not use them.
const LOW_LABEL: &str = "S:(ML;;NW;;;LW)";
/// The desktop's name in its window station.
const DESKTOP_NAME: &str = "NeoTeletextSound";
/// The longest window station name read back (`UOI_NAME`), in characters.
const MOST_NAME_CHARACTERS: usize = 256;

/// A window station and its one desktop, kept for as long as the helper
/// started on them lives.
#[derive(Debug)]
pub(crate) struct Station {
    handle: HWINSTA,
    desktop: HDESK,
    /// `station\desktop`, NUL-terminated, as `STARTUPINFO.lpDesktop` takes it.
    pub(super) name: Vec<u16>,
}

impl Station {
    /// Makes a window station and a desktop in it for the container `sid`
    /// alone. Called with the broker's starting turn held, since it changes
    /// the broker's own window station for the moment the desktop is made.
    pub(super) fn new(sid: &ContainerSid) -> io::Result<Self> {
        // SAFETY: no name (the system names it), no flags, full access, no
        // security attributes; the handle is owned by the `Station` made below.
        let station = unsafe { CreateWindowStationW(ptr::null(), 0, WINSTA_ALL_ACCESS, ptr::null()) };
        if station == 0 {
            return Err(step("making it"));
        }
        let mut made = Self { handle: station, desktop: 0, name: Vec::new() };
        let station_name = object_name(station)?;
        // SAFETY: GetProcessWindowStation takes nothing; the handle is the
        // process's own and is never closed here.
        let own = unsafe { GetProcessWindowStation() };
        // SAFETY: the station was made above; the process's own is put back
        // straight after the desktop is made.
        if unsafe { SetProcessWindowStation(station) } == 0 {
            return Err(step("entering it to make its desktop"));
        }
        let desktop_name = wide(DESKTOP_NAME);
        // SAFETY: the name is NUL-terminated and alive; no device or mode;
        // the handle is owned by `made`.
        let desktop = unsafe { CreateDesktopW(desktop_name.as_ptr(), ptr::null(), ptr::null(), 0, DESKTOP_ALL_ACCESS, ptr::null()) };
        let made_desktop = io::Error::last_os_error();
        // SAFETY: the process's own window station, read above.
        let restored = unsafe { SetProcessWindowStation(own) } != 0;
        if desktop == 0 {
            return Err(io::Error::new(made_desktop.kind(), format!("making its desktop: {made_desktop}")));
        }
        made.desktop = desktop;
        if !restored {
            return Err(step("returning to the broker's own"));
        }
        for object in [made.handle, made.desktop] {
            grant_and_label(object, sid.raw())?;
        }
        let mut name: Vec<u16> = station_name;
        name.push(u16::from(b'\\'));
        name.extend(desktop_name.iter().copied().take_while(|&character| character != 0));
        name.push(0);
        made.name = name;
        Ok(made)
    }
}

impl Drop for Station {
    fn drop(&mut self) {
        // SAFETY: each handle was made by `new` and is closed once, here.
        unsafe {
            if self.desktop != 0 {
                CloseDesktop(self.desktop);
            }
            CloseWindowStation(self.handle);
        }
    }
}

/// The last error, named by the step that met it.
fn step(what: &str) -> io::Error {
    let error = io::Error::last_os_error();
    io::Error::new(error.kind(), format!("{what}: {error}"))
}

/// The name of the window station `object`, without its terminating NUL.
fn object_name(object: HWINSTA) -> io::Result<Vec<u16>> {
    let mut name = vec![0_u16; MOST_NAME_CHARACTERS];
    let mut needed = 0_u32;
    let bytes = u32::try_from(name.len().saturating_mul(2)).unwrap_or(0);
    // SAFETY: the buffer is `bytes` long and alive; the call writes the
    // name and how many bytes it needed into live locals.
    if unsafe { GetUserObjectInformationW(object, UOI_NAME, name.as_mut_ptr().cast(), bytes, &raw mut needed) } == 0 {
        return Err(step("reading its name"));
    }
    let length = name.iter().position(|&character| character == 0).unwrap_or(name.len());
    name.truncate(length);
    Ok(name)
}

/// Grants `sid` full access to the window object `object`, adding to its
/// access list, and labels it low (see [`LOW_LABEL`]).
fn grant_and_label(object: isize, sid: PSID) -> io::Result<()> {
    let mut old: *mut ACL = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: the handle is live; the access list and its descriptor are
    // written to live locals, the descriptor freed below.
    let read = unsafe {
        GetSecurityInfo(
            object,
            SE_WINDOW_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            &raw mut old,
            ptr::null_mut(),
            &raw mut descriptor,
        )
    };
    if read != 0 {
        let error = io::Error::from_raw_os_error(i32::try_from(read).unwrap_or(0));
        return Err(io::Error::new(error.kind(), format!("reading its access list: {error}")));
    }
    let access = EXPLICIT_ACCESS_W {
        grfAccessPermissions: GENERIC_ALL,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: ptr::null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid.cast(),
        },
    };
    let mut new: *mut ACL = ptr::null_mut();
    // SAFETY: one live entry and the object's list, owned by `descriptor`;
    // the merged list is written to a live local, freed below.
    let merged = unsafe { SetEntriesInAclW(1, &raw const access, old, &raw mut new) };
    let written = if merged == 0 {
        // SAFETY: the handle is live and the list the one just made.
        unsafe { SetSecurityInfo(object, SE_WINDOW_OBJECT, DACL_SECURITY_INFORMATION, ptr::null_mut(), ptr::null_mut(), new, ptr::null()) }
    } else {
        merged
    };
    // SAFETY: each was allocated by the call that returned it and is not used again.
    unsafe {
        LocalFree(new.cast());
        LocalFree(descriptor);
    }
    if written != 0 {
        let error = io::Error::from_raw_os_error(i32::try_from(written).unwrap_or(0));
        return Err(io::Error::new(error.kind(), format!("writing its access list: {error}")));
    }
    label_low(object)
}

/// Puts the low mandatory label [`LOW_LABEL`] on the window object `object`.
fn label_low(object: isize) -> io::Result<()> {
    let text = wide(LOW_LABEL);
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: the text is NUL-terminated and alive; the descriptor is
    // written to a live local and freed below.
    if unsafe { ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), SDDL_REVISION_1, &raw mut descriptor, ptr::null_mut()) } == 0 {
        return Err(step("making its low label"));
    }
    let mut present = 0;
    let mut defaulted = 0;
    let mut label: *mut ACL = ptr::null_mut();
    // SAFETY: the descriptor was made above; the call writes into live locals.
    let found = unsafe { GetSecurityDescriptorSacl(descriptor, &raw mut present, &raw mut label, &raw mut defaulted) } != 0;
    let written = if found {
        // SAFETY: the handle is live and the label list is owned by `descriptor`.
        unsafe { SetSecurityInfo(object, SE_WINDOW_OBJECT, LABEL_SECURITY_INFORMATION, ptr::null_mut(), ptr::null_mut(), ptr::null(), label) }
    } else {
        1
    };
    // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
    unsafe { LocalFree(descriptor) };
    if written != 0 {
        return Err(io::Error::other("cannot label the sound helper's window station or desktop low"));
    }
    Ok(())
}
