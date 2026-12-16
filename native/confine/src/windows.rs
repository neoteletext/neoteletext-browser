//! The helpers' sandboxes on Windows, which the trusted core applies as
//! it starts them, as every sandboxed program on Windows does since
//! Vista: the token is the sandbox.
//!
//! - **A job object** with kill-on-close, one process at most and the UI
//!   restrictions the role allows: the helper dies with the trusted core
//!   and can start nothing.
//! - **Process mitigation policies:** DEP, ASLR, control-flow guard,
//!   strict handle checks, no extension points, no remote or
//!   low-integrity images, no dynamic code (Rust needs none), no child
//!   processes; and for a helper with no window, the Win32k system-call
//!   filter, so it cannot reach the window system at all.
//! - **An `AppContainer`** with no capabilities for every process: the
//!   decoder and the trusted core in a less privileged one, the interface
//!   and the sound helper in their own (decision 90: the interface's
//!   window and desktop are reached from a container, and it reaches no
//!   network and none of the user's files), and the network processes
//!   (the fetcher program, the keyboard and the updater) with no network
//!   capability either: they use the sockets the broker connects and
//!   duplicates into them (DEC-7502 items 6 and 8). A container's token
//!   is at low integrity, so it writes nothing of the user's either. The
//!   program's folder must grant read to `ALL APPLICATION PACKAGES`,
//!   which an installation under Program Files does and the installer
//!   sets elsewhere; when the `AppContainer` cannot be made or started,
//!   the process is not started at all (decision 58: security is never
//!   downgraded).
//!
//! - **An access list** on the new process and its first thread that
//!   names the user and SYSTEM alone, never the container, and for the
//!   roles that run several processes at once the same list as the
//!   default of the helper's token, for the threads it starts later: one
//!   decoder, script host or network process cannot open another
//!   (security review of 3 December 2026, finding P04-1).
//!
//! Only the pipe handles are inherited, by the handle list, and they are
//! inheritable only for the call that starts the helper, while no other
//! start of the broker's runs (finding P07-2); the
//! environment is the one the trusted core chose, and nothing else. A
//! helper starts detached from any console, its standard error a pipe
//! the broker relays (`crate::relay`), so it cannot type into the console the
//! browser was started from (decision 100 item 1, finding F-22).

#![expect(unsafe_code, reason = "the Win32 calls that create a confined process (requirement 10.12, decision 52)")]

use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::windows::io::FromRawHandle as _;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE};
use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;
use windows_sys::Win32::System::Threading::{ResumeThread, TerminateProcess};

use crate::broker::CHANNEL_VARIABLE;
use crate::broker::connect::CONNECTOR_VARIABLE;
use crate::{Process, Report, Role, Spawn};

mod acl;
mod attributes;
mod channel;
mod connector;
mod container;
mod descriptor;
mod foreign_window;
mod handles;
pub use foreign_window::pointer_in_window;
pub(crate) mod instance;
mod job;
mod machine_memory;
mod process;
pub mod realtime;
mod station;
mod time;

pub(crate) use channel::Channel;
pub(crate) use connector::{ClientEnd, ConnectorEnd, Handed, Received};
pub(crate) use machine_memory::physical_memory;
pub use process::Inner;
pub(crate) use time::{local_offset, processor_time};

use crate::relay::relay;
use acl::grant;
use attributes::start;
use container::container;
use descriptor::UserAndSystem;
use handles::{ContainerSid, Inheritable, Owned, Sid, last_error, pipe, starting};
pub(crate) use handles::{final_path_of, identity_of, links_of};
use job::job;

/// Grants `ALL APPLICATION PACKAGES` read and run on `folder` and
/// everything in it, as Program Files grants it, so the containers can
/// start the browser's programs from the user's own folder; the
/// installer's step (`installation-and-updates.md` section 4.2). No
/// administrator: the user owns the folder.
///
/// # Errors
/// When the folder's access list cannot be changed.
pub fn grant_packages_read(folder: &Path) -> io::Result<()> {
    acl::grant_packages_read(folder)
}

/// Removes the browser's `AppContainer` profiles, for the uninstaller
/// (requirement 13.20).
pub fn remove_containers() {
    container::remove_containers();
}

/// The SID of the fetcher's `AppContainer` as text, which the
/// administrator's loopback exemption names (decision 78).
///
/// # Errors
/// When Windows cannot derive it.
pub fn fetcher_container_sid() -> io::Result<String> {
    container::fetcher_sid()
}

/// A process's own side: its parent started it with the token, job and
/// policies that confine it.
pub(crate) fn apply() -> Report {
    Report { layers: vec![String::from("its parent's token, job and policies")] }
}

/// Starts a helper confined as its role says.
pub(crate) fn spawn(spawn: &Spawn<'_>) -> io::Result<Process> {
    // Every role runs in its container or not at all (decision 58); the
    // interface too, with no capabilities (decision 90).
    let sid = container(spawn.role).map_err(|error| io::Error::new(error.kind(), format!("cannot make its AppContainer: {error}")))?;
    spawn_in(spawn, &sid)
}

/// Whether several processes of `role` run at once in its one container:
/// a decoder for each channel, a script host for each tab and channel
/// (DEC-7266), a network process for each channel and jar (DEC-6990).
/// These are the roles one of whose processes could reach for another
/// (security review of 3 December 2026, finding P04-1), and they have no
/// window and no sound device, whose system libraries the narrowed default
/// access list might otherwise refuse something they make and open again.
fn has_siblings(role: Role) -> bool {
    matches!(role, Role::Decoder | Role::Script | Role::Network)
}

/// Starts `command`, a program of the browser's own that is not confined
/// (the file chooser), when no confined start has a helper's handles
/// inheritable: the standard library's start inherits every inheritable
/// handle of this process (security review of 3 December 2026, finding
/// P07-2; TODO-7600 section 4).
pub(crate) fn start_beside_helpers(command: &mut std::process::Command) -> io::Result<std::process::Child> {
    let _turn = starting();
    command.spawn()
}

/// What the first sub-authority of each helper's own capability is, after
/// the capability authority's `S-1-15-3`: the letters `NTTX` as a 32-bit
/// number, so that it is told apart from the system's capabilities, each
/// `S-1-15-3-` and one number (`winnt.h`, `SECURITY_CAPABILITY_*`), and
/// from the named ones, `S-1-15-3-1024-` and eight more.
const OWN_CAPABILITY_MARK: u32 = u32::from_be_bytes(*b"NTTX");

/// A capability that this helper process alone holds, `S-1-15-3-` then
/// [`OWN_CAPABILITY_MARK`], the broker's process number and a count of the
/// broker's starts: unique among the live processes, since every helper
/// ends with its broker's job (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`).
///
/// Its process's access list grants it (`UserAndSystem::new`), so a helper
/// can open its own process, which its siblings, who hold other ones,
/// cannot (finding P04-1). An `AppContainer` process passes an access check
/// only when the list grants its package, a capability it holds or `ALL
/// APPLICATION PACKAGES`, and a list naming the user and SYSTEM alone let
/// the helper not even open itself: Winsock's `WSADuplicateSocketW`, which
/// the standard library's `TcpStream::try_clone` calls with the process's
/// own number, then failed (`WSAEINVAL`, 10022), and the engine's HTTP
/// connection, which clones its socket for reading, never sent its request,
/// so a confined fetcher reached no channel (measured in the Windows
/// virtual machine on 16 December 2026, TODO-8330).
fn own_capability() -> io::Result<Sid> {
    static STARTED: AtomicU32 = AtomicU32::new(0);
    let start = STARTED.fetch_add(1, Ordering::Relaxed);
    Sid::parse(&format!("S-1-15-3-{OWN_CAPABILITY_MARK}-{}-{start}", std::process::id()))
}

/// The window station and desktop of its own `role` starts on, if any: the
/// sound helper keeps the window system, so it starts where no screen of
/// the user's is to be read (TODO-8331, DEC-8329).
fn own_station(role: Role, sid: &ContainerSid) -> io::Result<Option<station::Station>> {
    if role != Role::Sound {
        return Ok(None);
    }
    station::Station::new(sid).map(Some).map_err(|error| io::Error::new(error.kind(), format!("cannot make its window station: {error}")))
}

/// Starts a helper confined as its role says, in the container `sid`.
fn spawn_in(spawn: &Spawn<'_>, sid: &ContainerSid) -> io::Result<Process> {
    let (their_stdin, our_stdin) = pipe()?;
    let (our_stdout, their_stdout) = pipe()?;
    // SAFETY: GetStdHandle takes a constant and returns a handle this process already
    // has, or none; it is only compared, never closed.
    let stderr = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    // The helper's standard error is a pipe the broker relays, never the
    // broker's own, which may be a console (decision 100 item 1).
    let errors = if stderr != 0 && stderr != INVALID_HANDLE_VALUE { Some(pipe()?) } else { None };
    let mut inherited = vec![their_stdin.raw(), their_stdout.raw()];
    if let Some((_, theirs)) = &errors {
        inherited.push(theirs.raw());
    }
    // The interface's own channel to the broker (DEC-1551 item 3), the
    // sound helper's, on which it is handed its instrument process's pipes
    // (DEC-7605), or a network helper's connector channel (DEC-7502 item
    // 1): two more pipes, their handle values named in its environment.
    let mut environment = spawn.environment.to_vec();
    let variable = if spawn.role.has_broker_channel() { CHANNEL_VARIABLE } else { CONNECTOR_VARIABLE };
    let channel = if spawn.role.has_broker_channel() || spawn.role.is_connected_by_the_broker() {
        let (their_reader, our_writer) = pipe()?;
        let (our_reader, their_writer) = pipe()?;
        inherited.extend([their_reader.raw(), their_writer.raw()]);
        environment.push((OsString::from(variable), OsString::from(format!("{},{}", their_reader.raw().cast_unsigned(), their_writer.raw().cast_unsigned()))));
        Some((our_reader, our_writer, their_reader, their_writer))
    } else {
        None
    };
    let spawn = &Spawn { environment: &environment, ..*spawn };
    let job = job(spawn.role, spawn.role.memory_limit(spawn.arguments))?;
    let mut report = Report { layers: vec![String::from("job object"), String::from("mitigation policies"), String::from("no child processes")] };
    // No container has a network capability: the network processes use
    // the sockets the broker shares with them (DEC-7502 item 8). Each
    // process holds one capability of its own instead (`own_capability`).
    let capabilities: Vec<Sid> = vec![own_capability()?];
    if matches!(spawn.role, Role::Core | Role::Updater)
        && let Some(folder) = spawn.writable
    {
        grant(folder, sid)?;
    }
    let their_stderr = errors.as_ref().map_or(0, |(_, theirs)| theirs.raw());
    // The new process and its first thread open to this user and SYSTEM
    // alone, never to the container they run in (finding P04-1).
    let access = UserAndSystem::new(capabilities.first()).map_err(|error| io::Error::new(error.kind(), format!("cannot make its access list: {error}")))?;
    let information = {
        // The helper's handles are inheritable for this one call, and no
        // other start of the broker's runs meanwhile (finding P07-2). The
        // handles are cleared, then the turn given up, in that order.
        let _turn = starting();
        let station = own_station(spawn.role, sid)?;
        let _inheritable = Inheritable::make(&inherited)?;
        let desktop = station.as_ref().map(|station| station.name.as_slice());
        let information = start(spawn, &inherited, [their_stdin.raw(), their_stdout.raw(), their_stderr], sid, &capabilities, &access, desktop)
            .map_err(|error| io::Error::new(error.kind(), format!("cannot start in its AppContainer: {error}")))?;
        (information, station)
    };
    let (information, station) = information;
    report.layers.extend(station.as_ref().map(|_| String::from("own window station")));
    report.layers.push(String::from(if matches!(spawn.role, Role::Decoder | Role::Script | Role::Instruments | Role::Core) {
        "less privileged AppContainer"
    } else {
        "AppContainer"
    }));
    let process = Owned::new(information.hProcess);
    let thread = Owned::new(information.hThread);
    // Before it runs a single instruction, what it will make with no
    // access list of its own, its later threads above all, opens to this
    // user and SYSTEM alone as well (finding P04-1). A layer like the
    // others: a helper that cannot have it does not run (decision 58).
    if has_siblings(spawn.role)
        && let Err(error) = access.make_default_of(process.raw())
    {
        // SAFETY: the suspended process this function started, its handle still owned here.
        unsafe { TerminateProcess(process.raw(), 1) };
        return Err(io::Error::new(error.kind(), format!("cannot set its default access list: {error}")));
    }
    // Into the job before it runs a single instruction.
    // SAFETY: the job and the process are handles this function made and owns, alive to
    // the end of it.
    if unsafe { AssignProcessToJobObject(job.raw(), process.raw()) } == 0 {
        let error = last_error();
        // SAFETY: the suspended process this function started, its handle still owned here.
        unsafe { TerminateProcess(process.raw(), 1) };
        return Err(error);
    }
    // SAFETY: the process's first thread, started suspended, its handle owned here.
    if unsafe { ResumeThread(thread.raw()) } == u32::MAX {
        let error = last_error();
        // SAFETY: as above.
        unsafe { TerminateProcess(process.raw(), 1) };
        return Err(error);
    }
    drop(thread);
    drop(their_stdin);
    drop(their_stdout);
    let ends = channel.map(|(our_reader, our_writer, their_reader, their_writer)| {
        drop(their_reader);
        drop(their_writer);
        // SAFETY: our ends of the channel's pipes, made by `pipe` and owned only by these,
        // forgotten below so each file becomes the one owner.
        let ends = unsafe { (File::from_raw_handle(our_reader.raw() as _), File::from_raw_handle(our_writer.raw() as _)) };
        std::mem::forget(our_reader);
        std::mem::forget(our_writer);
        ends
    });
    // SAFETY: the process this function started, its handle owned here.
    let process_number = unsafe { windows_sys::Win32::System::Threading::GetProcessId(process.raw()) };
    if let Some((ours, theirs)) = errors {
        drop(theirs);
        // SAFETY: our end of the standard error pipe, made by `pipe` and owned only by
        // `ours`, forgotten below so the file becomes its one owner.
        let pipe = unsafe { File::from_raw_handle(ours.raw() as _) };
        std::mem::forget(ours);
        relay(pipe)?;
    }
    // SAFETY: our end of the input pipe, made by `pipe` and owned only by `our_stdin`,
    // forgotten below so the file becomes its one owner.
    let stdin = unsafe { File::from_raw_handle(our_stdin.raw() as _) };
    // SAFETY: likewise our end of the output pipe.
    let stdout = unsafe { File::from_raw_handle(our_stdout.raw() as _) };
    std::mem::forget(our_stdin);
    std::mem::forget(our_stdout);
    let inner = Inner::new(process.raw(), job.raw(), station);
    std::mem::forget(process);
    std::mem::forget(job);
    let role = spawn.role;
    let mut process = Process::new(Some(stdin), Some(stdout), inner, report);
    if let Some((reader, writer)) = ends {
        if role.has_broker_channel() {
            process.broker_side = Some(Channel::new(reader, writer));
        } else {
            process.connector_side = Some(ConnectorEnd::new(reader, writer, process_number));
        }
    }
    Ok(process)
}

/// Starts the trusted core confined, its standard input and output the
/// broker's two pipes to it.
pub(crate) fn start_core(spawn: &Spawn<'_>) -> io::Result<(Process, Channel)> {
    let mut process = self::spawn(spawn)?;
    let writer = process.stdin.take().ok_or_else(|| io::Error::other("the core has no input"))?;
    let reader = process.stdout.take().ok_or_else(|| io::Error::other("the core has no output"))?;
    Ok((process, Channel::new(reader, writer)))
}

#[cfg(test)]
mod security_tests;
#[cfg(test)]
mod tests;
