//! Access lists that name this user and SYSTEM and no one else, and the
//! user a process runs as (security review of 3 December 2026, findings
//! P04-1 and P05-1; TODO-7589, TODO-7600 section 3).
//!
//! An object made with no security descriptor takes its access list from
//! the default list of the token that makes or owns it. For a process in an
//! `AppContainer` that default grants the package's own identifier
//! everything, so every process of one profile opens every other; for a
//! named pipe it grants Everyone read. A list that names the user and
//! SYSTEM alone grants no `AppContainer` anything: the access check of a
//! container's token passes only when the list also grants its package
//! identifier, a capability or `ALL APPLICATION PACKAGES` (Microsoft,
//! "`AppContainer` isolation", the sections "Credential isolation" and
//! "Process isolation"; "How DACLs control access to an object").

#![expect(unsafe_code, reason = "the Win32 calls that build a security descriptor and read a token's user (requirement 10.12, decision 52)")]

use std::io;
use std::ptr;

use windows_sys::Win32::Foundation::{GENERIC_ALL, HANDLE, LocalFree, PSID};
use windows_sys::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GRANT_ACCESS, NO_MULTIPLE_TRUSTEE, SetEntriesInAclW, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_IS_USER, TRUSTEE_IS_WELL_KNOWN_GROUP,
    TRUSTEE_TYPE, TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    ACL, CreateWellKnownSid, EqualSid, GetTokenInformation, InitializeSecurityDescriptor, NO_INHERITANCE, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR,
    SetSecurityDescriptorDacl, SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_DEFAULT_DACL, TOKEN_QUERY, TOKEN_USER, TokenDefaultDacl, TokenUser,
    WinLocalSystemSid,
};
use windows_sys::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};

use super::handles::{Owned, SID_MAX_SUB_AUTHORITIES, Sid, last_error};

/// The longest SID, in bytes: the SDK's `SECURITY_MAX_SID_SIZE`
/// (`winnt.h`), `sizeof(SID) - sizeof(DWORD) + SID_MAX_SUB_AUTHORITIES *
/// sizeof(DWORD)`, 68: a revision byte, a count byte, six bytes of
/// authority, then the sub-authorities.
const MAX_SID_BYTES: usize = 1 + 1 + 6 + SID_MAX_SUB_AUTHORITIES * size_of::<u32>();
/// Room for the longest SID, in 64-bit words, so that it is aligned for
/// the SID's fields.
const SID_WORDS: usize = MAX_SID_BYTES.div_ceil(size_of::<u64>());
/// Room for what `GetTokenInformation(TokenUser)` writes, in 64-bit
/// words: a `TOKEN_USER`, whose one pointer names the SID that follows it
/// in the same buffer.
const TOKEN_USER_WORDS: usize = (size_of::<TOKEN_USER>() + MAX_SID_BYTES).div_ceil(size_of::<u64>());

/// The user a token runs as: the buffer `GetTokenInformation` filled,
/// whose `TOKEN_USER` points at the SID beside it.
pub(super) struct User {
    storage: Vec<u64>,
}

impl User {
    /// The user's SID, alive as long as this value.
    pub(super) fn raw(&self) -> PSID {
        // SAFETY: `of_token` filled the storage with a TOKEN_USER, for which the 64-bit
        // words are aligned and long enough; its pointer names a SID in the same heap
        // buffer, which does not move when this value does.
        unsafe { (*self.storage.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }

    /// Whether `other` is the same user.
    pub(super) fn is(&self, other: &Self) -> bool {
        // SAFETY: both are valid SIDs their values keep alive for the call.
        unsafe { EqualSid(self.raw(), other.raw()) != 0 }
    }

    /// The user of the open token `token`, which must allow `TOKEN_QUERY`.
    fn of_token(token: &Owned) -> io::Result<Self> {
        let mut storage = vec![0_u64; TOKEN_USER_WORDS];
        let room = u32::try_from(size_of_val(storage.as_slice())).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let mut written = 0_u32;
        // SAFETY: the token is open and owned by the caller; the buffer is a live vector of
        // `room` bytes, aligned for a TOKEN_USER, and the length is written to a live local.
        if unsafe { GetTokenInformation(token.raw(), TokenUser, storage.as_mut_ptr().cast(), room, &raw mut written) } == 0 {
            return Err(last_error());
        }
        Ok(Self { storage })
    }

    /// The user this process runs as.
    pub(super) fn own() -> io::Result<Self> {
        // SAFETY: GetCurrentProcess takes nothing and returns a pseudo-handle that is
        // never closed.
        let process = unsafe { GetCurrentProcess() };
        Self::of_token(&token_of(process, TOKEN_QUERY)?)
    }

    /// The user the process numbered `process` runs as. A process of
    /// another user refuses the open or its token, which is an error here,
    /// as it must be: the caller trusts only its own user.
    pub(super) fn of_process(process: u32) -> io::Result<Self> {
        // The least access that reaches a process's token (Microsoft,
        // "Process Security and Access Rights").
        // SAFETY: OpenProcess takes constants and a number, and returns a handle or none.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process) };
        if handle == 0 {
            return Err(last_error());
        }
        let handle = Owned::new(handle);
        Self::of_token(&token_of(handle.raw(), TOKEN_QUERY)?)
    }
}

/// The token of the process `process`, opened for `access`.
fn token_of(process: HANDLE, access: u32) -> io::Result<Owned> {
    let mut token: HANDLE = 0;
    // SAFETY: `process` is a handle the caller keeps open, or this process's
    // pseudo-handle; the token is written to a live local and owned by `Owned`.
    if unsafe { OpenProcessToken(process, access, &raw mut token) } == 0 {
        return Err(last_error());
    }
    Ok(Owned::new(token))
}

/// One entry of an access list: everything, for `sid`, on the object
/// alone.
fn everything_for(sid: PSID, kind: TRUSTEE_TYPE) -> EXPLICIT_ACCESS_W {
    EXPLICIT_ACCESS_W {
        // The generic right, which each object type maps to its own "all
        // access": a process's, a thread's, a pipe's.
        grfAccessPermissions: GENERIC_ALL,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: ptr::null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: kind,
            ptstrName: sid.cast(),
        },
    }
}

/// A security descriptor whose access list grants this process's user and
/// SYSTEM everything and names no one else: no package identifier, no
/// `ALL APPLICATION PACKAGES`, not Everyone; for a helper's process, its
/// threads and its token's default list, also the capability that helper
/// alone holds (`own`), so that it can open itself and no sibling can.
pub(super) struct UserAndSystem {
    /// Boxed, so that the pointer `attributes` gives stays good when this
    /// value moves.
    descriptor: Box<SECURITY_DESCRIPTOR>,
    /// The list the descriptor points at, which `SetEntriesInAclW`
    /// allocated.
    list: *mut ACL,
}

impl UserAndSystem {
    /// Builds the descriptor (Microsoft, "Creating a Security Descriptor
    /// for a New Object in C++", which is these calls in this order).
    pub(super) fn new(own: Option<&Sid>) -> io::Result<Self> {
        let user = User::own()?;
        let mut system = [0_u64; SID_WORDS];
        let mut system_bytes = u32::try_from(size_of_val(&system)).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: the SID is written into a live local of the size given, aligned for it;
        // no domain SID is needed for SYSTEM.
        if unsafe { CreateWellKnownSid(WinLocalSystemSid, ptr::null_mut(), system.as_mut_ptr().cast(), &raw mut system_bytes) } == 0 {
            return Err(last_error());
        }
        let mut entries = vec![everything_for(user.raw(), TRUSTEE_IS_USER), everything_for(system.as_mut_ptr().cast(), TRUSTEE_IS_WELL_KNOWN_GROUP)];
        entries.extend(own.map(|own| everything_for(own.raw(), TRUSTEE_IS_UNKNOWN)));
        let count = u32::try_from(entries.len()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        let mut list: *mut ACL = ptr::null_mut();
        // SAFETY: the entries are a live local of the count given, their SIDs alive for the
        // call, which copies them; no old list; the new one is written to a live local and
        // freed when `Self` drops.
        let made = unsafe { SetEntriesInAclW(count, entries.as_ptr(), ptr::null(), &raw mut list) };
        if made != 0 {
            return Err(io::Error::from_raw_os_error(i32::try_from(made).unwrap_or(0)));
        }
        // From here `Self` owns the list, so every early return frees it.
        // SAFETY: an all-zero SECURITY_DESCRIPTOR is a valid value of a plain C struct,
        // which InitializeSecurityDescriptor then fills.
        let mut this = Self { descriptor: Box::new(unsafe { std::mem::zeroed() }), list };
        let descriptor: *mut SECURITY_DESCRIPTOR = &raw mut *this.descriptor;
        // SAFETY: the descriptor is a live, boxed SECURITY_DESCRIPTOR of the absolute form.
        if unsafe { InitializeSecurityDescriptor(descriptor.cast(), SECURITY_DESCRIPTOR_REVISION) } == 0 {
            return Err(last_error());
        }
        // SAFETY: the descriptor was initialised above; the list is the one this value owns
        // and outlives the descriptor's every use. Present, and not a default.
        if unsafe { SetSecurityDescriptorDacl(descriptor.cast(), 1, this.list, 0) } == 0 {
            return Err(last_error());
        }
        Ok(this)
    }

    /// The descriptor as the security attributes of a new object, whose
    /// handle is not inherited. They point into this value, which must
    /// outlive the call that takes them.
    pub(super) fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(0),
            lpSecurityDescriptor: ptr::from_ref::<SECURITY_DESCRIPTOR>(&self.descriptor).cast_mut().cast(),
            bInheritHandle: 0,
        }
    }

    /// Makes this list the default one of the token of `process`, a
    /// helper not yet running: what the helper makes without a descriptor
    /// of its own, its later threads above all, then takes this list
    /// instead of one that grants its whole package (Microsoft,
    /// `SetTokenInformation` with `TokenDefaultDacl`, which needs
    /// `TOKEN_ADJUST_DEFAULT`). The thread a process starts with gets its
    /// descriptor from `CreateProcessW`; every later one gets the token's
    /// default, and a thread opened with `THREAD_SET_CONTEXT` is the
    /// process taken over.
    pub(super) fn make_default_of(&self, process: HANDLE) -> io::Result<()> {
        let token = token_of(process, TOKEN_ADJUST_DEFAULT)?;
        let default = TOKEN_DEFAULT_DACL { DefaultDacl: self.list };
        let bytes = u32::try_from(size_of::<TOKEN_DEFAULT_DACL>()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: the token is open and owned here; the structure is a live local of the
        // size given, and the list it names is alive, and copied by the call.
        if unsafe { SetTokenInformation(token.raw(), TokenDefaultDacl, ptr::from_ref(&default).cast(), bytes) } == 0 {
            return Err(last_error());
        }
        Ok(())
    }
}

impl Drop for UserAndSystem {
    fn drop(&mut self) {
        // SAFETY: SetEntriesInAclW allocated the list with LocalAlloc; it is freed once,
        // here, after the descriptor's last use.
        unsafe { LocalFree(self.list.cast()) };
    }
}
