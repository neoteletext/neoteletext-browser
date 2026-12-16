//! The interface's and the sound helper's own root (DEC-7610, finding P03-5
//! of the security review of 3 December 2026; before it decision 86,
//! finding F-01). Both may open local sockets, for the display and the
//! sound server, and Landlock up to version 6 does not stop a `connect` by
//! path, so any socket either can name, it can reach: the session bus,
//! where systemd starts any program unconfined, and the system bus, which
//! decision 86 hid by covering `/run`, `/tmp` and the runtime folder, and
//! after that every socket elsewhere, such as an SSH connection-sharing
//! socket under the home folder, `gpg-agent`'s, or LXD's under `/var/snap`.
//! So each starts in a root of its own: an empty in-memory file system in
//! the mount namespace it made with its user namespace, entered with
//! `pivot_root(2)`, holding only mounts of what the role is permitted, each
//! where the host has it: the paths Landlock lets it read
//! (`paths::readable`), read-only, and the sound devices the sound helper
//! writes; empty private `/run`, `/tmp` and runtime folder, as decision 86
//! covered them, holding only the sockets the role needs ([`needed`]).
//! For the interface that is its Wayland display's socket alone: the X
//! server's socket and the X authority file are never mounted back, so it
//! cannot reach an X server, Xwayland included, where any client may type
//! into and read every other (DEC-7604 item 3). Nothing else exists in its
//! view, a socket made after it started included, whatever the kernel's
//! Landlock.
//!
//! Every other role starts in a root of its own as well (TODO-8324,
//! DEC-8322; `sandboxing.md` section 13):
//! Landlock keeps them from reading and writing the host's files, but not
//! from naming them, which `stat(2)`, `access(2)` and `readlink(2)` do,
//! nor from the calls that change a file's attributes. Their root holds
//! nothing of the host's but the folder the trusted core or the updater
//! writes, read-write; no `/run`, `/tmp` or `/proc` at all.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "file access: the confinement's own setup: a helper's own root, holding only its permitted paths (DEC-7471 item 1)"
)]
#![expect(
    unsafe_code,
    reason = "mount, open_tree, move_mount, mount_setattr, pivot_root and umount2, which the standard library does not offer (requirement 10.12, decision 86, DEC-7610)"
)]

use std::collections::BTreeMap;
use std::ffi::{CStr, CString, OsString};
use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Component, Path, PathBuf};

use super::paths;

use crate::Role;

/// The folders covered, besides the runtime folder: where the system's and
/// the session's sockets live (the session bus, the system bus, agents'
/// sockets, and the X server's under `/tmp/.X11-unix`, which stay covered:
/// DEC-7604).
const COVERED: [&str; 2] = ["/run", "/tmp"];
/// Each private folder's size: it holds only the folders and empty files
/// the sockets are mounted on, and the helper writes nothing there.
const PRIVATE_BYTES: usize = 64 * 1024;
/// Each private folder's most entries: a few sockets and their folders.
const PRIVATE_ENTRIES: usize = 64;
/// Only its owner may look in a private folder or a folder made in it.
const PRIVATE_MODE: u32 = 0o700;
/// `PipeWire`'s socket in its runtime folder (`PW_DEFAULT_REMOTE`).
const PIPEWIRE_SOCKET: &str = "pipewire-0";
/// `PulseAudio`'s socket in the runtime folder, and in `PULSE_RUNTIME_PATH`.
const PULSE_SOCKET: &str = "native";
/// `PulseAudio`'s folder in the runtime folder.
const PULSE_FOLDER: &str = "pulse";
/// The prefix of a local socket in `PULSE_SERVER` (`pulse-client.conf(5)`).
const PULSE_LOCAL: &str = "unix:";

/// An absolute path from the environment variable `name`.
fn absolute(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute())
}

/// The sockets `role` needs from the covered folders. The interface's is
/// its Wayland display's, never the X server's named by `DISPLAY` nor the
/// authority file named by `XAUTHORITY` (DEC-7604 item 3).
fn needed(role: Role) -> Vec<PathBuf> {
    let runtime = absolute("XDG_RUNTIME_DIR");
    let mut paths = Vec::new();
    match role {
        Role::Interface => {
            // The one rule for where the display is, which the broker
            // looked by before it started anything (DEC-7604 item 1).
            paths.extend(super::display::wayland_path_here());
        }
        Role::Sound => {
            if let Some(folder) = absolute("PIPEWIRE_RUNTIME_DIR").or_else(|| runtime.clone()) {
                paths.push(folder.join(PIPEWIRE_SOCKET));
            }
            if let Some(folder) = absolute("PULSE_RUNTIME_PATH").or_else(|| runtime.as_ref().map(|runtime| runtime.join(PULSE_FOLDER))) {
                paths.push(folder.join(PULSE_SOCKET));
            }
            paths.extend(
                std::env::var("PULSE_SERVER").ok().and_then(|server| server.strip_prefix(PULSE_LOCAL).map(PathBuf::from)).filter(|path| path.is_absolute()),
            );
        }
        Role::Decoder | Role::Script | Role::Instruments | Role::Network | Role::Core | Role::Updater => {}
    }
    paths
}

/// The folders to cover: `/run`, `/tmp` and the runtime folder where it is
/// elsewhere, each as it is reached, links resolved.
fn covered() -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = COVERED.iter().filter_map(|folder| fs::canonicalize(folder).ok()).collect();
    if let Some(runtime) = absolute("XDG_RUNTIME_DIR").and_then(|runtime| fs::canonicalize(runtime).ok())
        && runtime.is_dir()
        && !folders.iter().any(|folder| runtime.starts_with(folder))
    {
        folders.push(runtime);
    }
    folders
}

/// `path` as the C string the system calls take.
fn c_path(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

/// The result of a system call that returns -1 and sets `errno`.
fn checked(result: libc::c_long) -> io::Result<libc::c_long> {
    if result < 0 { Err(io::Error::last_os_error()) } else { Ok(result) }
}

/// Where the new root is made before `pivot_root(2)` makes it the root: a
/// folder every system has (the Filesystem Hierarchy Standard's `/tmp`). It
/// is covered in the helper's own mount namespace only, and what the root
/// takes from beneath it is taken first ([`plan`]).
const STAGING: &str = "/tmp";
/// The new root's size: it holds only folders, empty files and links, on
/// and through which the permitted paths are reached, and it is made
/// read-only once built.
const ROOT_BYTES: usize = 1024 * 1024;
/// The new root's most entries: the folders on the way to each permitted
/// path and each path's mount point or link, a few hundred at most (some
/// fifty paths, each a few folders deep).
const ROOT_ENTRIES: usize = 1024;
/// The most links followed resolving one path, as many as the kernel
/// follows (`path_resolution(7)`: "a maximum of 40 symbolic links").
const MOST_LINKS: usize = 40;
/// Every private file system made here: no devices, set-user-ID programs or
/// programs run from it. A mount of the host's in the new root keeps its
/// own flags, so the sound devices still open.
const PRIVATE_FLAGS: libc::c_ulong = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;

/// `mount(2)` with no source data but `data`.
fn mount(source: &str, target: &Path, kind: &str, flags: libc::c_ulong, data: Option<&str>) -> io::Result<()> {
    let source = CString::new(source).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let target = c_path(target)?;
    let kind = CString::new(kind).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let data = data.map(CString::new).transpose().map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let data_pointer = data.as_ref().map_or(std::ptr::null(), |data| data.as_ptr().cast());
    // SAFETY: every pointer is to a NUL-terminated string alive for the
    // call, or null where mount(2) allows it (the data).
    let result = unsafe { libc::mount(source.as_ptr(), target.as_ptr(), kind.as_ptr(), flags, data_pointer) };
    checked(libc::c_long::from(result)).map(drop)
}

/// A detached copy of the mount of `path` and of every mount beneath it
/// (`open_tree(2)` with `OPEN_TREE_CLONE` and `AT_RECURSIVE`, as a
/// recursive bind mount, `mount(2)`'s `MS_BIND | MS_REC`), to be put in
/// the new root. Recursive, as a folder may hold mounts of the host's that
/// the kernel keeps joined to it in a namespace of the user's
/// (`mount_namespaces(7)`, "locked" mounts), and a copy without them is
/// refused.
fn capture(path: &Path) -> io::Result<OwnedFd> {
    let name = c_path(path)?;
    let flags = libc::OPEN_TREE_CLONE | libc::OPEN_TREE_CLOEXEC | libc::AT_RECURSIVE.cast_unsigned();
    // SAFETY: open_tree takes a descriptor, a NUL-terminated path alive for
    // the call, and flags.
    let result = checked(unsafe { libc::syscall(libc::SYS_open_tree, libc::AT_FDCWD, name.as_ptr(), flags) })?;
    let descriptor = RawFd::try_from(result).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
    // SAFETY: the kernel just returned this descriptor, which nothing else
    // holds.
    Ok(unsafe { OwnedFd::from_raw_fd(descriptor) })
}

/// Mounts the captured `tree` on `target` (`move_mount(2)`).
fn attach(tree: &OwnedFd, target: &Path) -> io::Result<()> {
    let target = c_path(target)?;
    let empty = c"";
    // SAFETY: move_mount takes descriptors, NUL-terminated paths alive for
    // the call (the source's empty, as MOVE_MOUNT_F_EMPTY_PATH asks), and
    // flags.
    let result =
        unsafe { libc::syscall(libc::SYS_move_mount, tree.as_raw_fd(), empty.as_ptr(), libc::AT_FDCWD, target.as_ptr(), libc::MOVE_MOUNT_F_EMPTY_PATH) };
    checked(result).map(drop)
}

/// Makes the mount `path` names from `directory` read-only, and with
/// `AT_RECURSIVE` in `flags` every mount beneath it too
/// (`mount_setattr(2)`), leaving its other flags as they are: those of a
/// mount of the host's are locked in a namespace of the user's, and
/// `mount(2)`'s remount would have to repeat each.
fn read_only(directory: RawFd, path: &CStr, flags: libc::c_int) -> io::Result<()> {
    let attributes = libc::mount_attr { attr_set: libc::MOUNT_ATTR_RDONLY, attr_clr: 0, propagation: 0, userns_fd: 0 };
    // SAFETY: mount_setattr takes a descriptor, a NUL-terminated path alive
    // for the call, flags, and the attributes it reads, a structure alive
    // for the call of the size given.
    let result = unsafe { libc::syscall(libc::SYS_mount_setattr, directory, path.as_ptr(), flags, &raw const attributes, size_of::<libc::mount_attr>()) };
    checked(result).map(drop)
}

/// One step of a path as [`links_on`] walks it.
enum Step {
    /// `..`: to the folder that holds the one reached.
    Up,
    /// Into the entry of this name.
    Into(OsString),
}

/// Puts the steps of `path` on `ahead`, the first last, so it is taken
/// next.
fn push_steps(ahead: &mut Vec<Step>, path: &Path) {
    for component in path.components().rev() {
        match component {
            Component::Normal(name) => ahead.push(Step::Into(name.to_owned())),
            Component::ParentDir => ahead.push(Step::Up),
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
}

/// The symbolic links met resolving the absolute `path`, as the kernel
/// resolves it (`path_resolution(7)`), each where it is, its folder
/// resolved, with what it holds: the helper is given paths as its
/// environment and the lists name them, which may lead through links the
/// new root must hold too (`/lib` to `usr/lib`, `/sys/class/dmi/id` into
/// `/sys/devices`). Where each leads is mounted at its resolved place.
fn links_on(path: &Path) -> io::Result<Vec<(PathBuf, PathBuf)>> {
    let mut links = Vec::new();
    let mut reached = PathBuf::from("/");
    let mut ahead = Vec::new();
    push_steps(&mut ahead, path);
    while let Some(step) = ahead.pop() {
        let Step::Into(name) = step else {
            // `..`; the root's is the root, as `pop` leaves it.
            let _ = reached.pop();
            continue;
        };
        let next = reached.join(name);
        if !fs::symlink_metadata(&next)?.file_type().is_symlink() {
            reached = next;
            continue;
        }
        if links.len() >= MOST_LINKS {
            return Err(io::Error::from_raw_os_error(libc::ELOOP));
        }
        let target = fs::read_link(&next)?;
        if target.is_absolute() {
            reached = PathBuf::from("/");
        }
        push_steps(&mut ahead, &target);
        links.push((next, target));
    }
    Ok(links)
}

/// What the new root holds at one place.
enum Held {
    /// A detached copy of the host's mount of the path ([`capture`]), with
    /// whether the path is a folder and whether the helper writes it; it is
    /// read-only otherwise.
    Mount { tree: OwnedFd, folder: bool, written: bool },
    /// An empty private folder, as decision 86 covered `/run`, `/tmp` and
    /// the runtime folder with.
    Covered,
    /// A symbolic link as the host has it, holding this.
    Link(PathBuf),
}

/// The new root, planned while the host's folders are still in view.
struct Plan {
    /// What it holds, by where: a `BTreeMap`, so a folder comes before
    /// what lies in it.
    held: BTreeMap<PathBuf, Held>,
    /// The paths of `paths::readable` it must show, each as the list names
    /// it: Landlock's rules are made from the same list in the new root, so
    /// a path of it missing there would be a path the helper was meant to
    /// read and cannot.
    shown: Vec<PathBuf>,
}

impl Plan {
    /// Keeps the host's mount of `place`, written or read-only; a place
    /// kept already is written if either says so.
    fn keep(&mut self, place: PathBuf, written: bool) -> Result<(), String> {
        match self.held.get_mut(&place) {
            Some(Held::Mount { written: already, .. }) => *already |= written,
            // A covered folder or a link is there already: nothing of the
            // host's is put over it.
            Some(Held::Covered | Held::Link(_)) => {}
            None => {
                let folder = place.is_dir();
                let tree = capture(&place).map_err(|error| format!("cannot keep {}: {error}", place.display()))?;
                self.held.insert(place, Held::Mount { tree, folder, written });
            }
        }
        Ok(())
    }

    /// Holds every link on the way to `path` ([`links_on`]).
    fn links_on_the_way(&mut self, path: &Path) -> Result<(), String> {
        for (place, target) in links_on(path).map_err(|error| format!("cannot follow {}: {error}", path.display()))? {
            self.held.entry(place).or_insert(Held::Link(target));
        }
        Ok(())
    }
}

/// Whether `role` reads anything of the host's (`paths::readable`): the
/// interface and the sound helper, whose `/proc` is their own process
/// namespace's and whose sockets live in the covered folders.
pub(super) fn reads_proc(role: Role) -> bool {
    matches!(role, Role::Interface | Role::Sound)
}

/// What `role`'s new root holds, from the lists Landlock is given and the
/// sockets the role needs, so the two cannot disagree (DEC-7610 item 2):
/// - `/run`, `/tmp` and the runtime folder, empty and private ([`covered`]);
///   a path of `paths::readable` beneath one is not there, as when they
///   were covered (decision 86);
/// - every other path of `paths::readable`, read-only;
/// - for the sound helper its sound devices ([`paths::SOUND_DEVICES`]),
///   which it writes, as Landlock lets it;
/// - each socket or file [`needed`] names that exists, wherever it is,
///   read-only: a path that does not exist is not needed, and a folder
///   would bring back whatever it holds;
/// - for the trusted core and the updater the folder each writes, as
///   Landlock lets it, where it exists;
/// - and every link on the way to each, as the host has it.
///
/// A role that reads nothing of the host's has no covered folders: its
/// root holds no `/run`, `/tmp` or runtime folder at all (TODO-8324).
fn plan(role: Role, writable: Option<&Path>) -> Result<Plan, String> {
    let covered = if reads_proc(role) { covered() } else { Vec::new() };
    let mut plan = Plan { held: BTreeMap::new(), shown: Vec::new() };
    for folder in &covered {
        plan.held.insert(folder.clone(), Held::Covered);
    }
    for folder in COVERED.iter().map(PathBuf::from).chain(absolute("XDG_RUNTIME_DIR")) {
        if !covered.is_empty() && folder.is_dir() {
            plan.links_on_the_way(&folder)?;
        }
    }
    for path in paths::readable(role) {
        let place = fs::canonicalize(&path).map_err(|error| format!("cannot resolve {}: {error}", path.display()))?;
        if covered.iter().any(|folder| place.starts_with(folder) && place != *folder) {
            continue;
        }
        plan.links_on_the_way(&path)?;
        if !covered.contains(&place) {
            plan.keep(place, false)?;
        }
        plan.shown.push(path);
    }
    let devices = Path::new(paths::SOUND_DEVICES);
    if role == Role::Sound
        && let Ok(place) = fs::canonicalize(devices)
    {
        plan.links_on_the_way(devices)?;
        plan.keep(place, true)?;
    }
    if matches!(role, Role::Core | Role::Updater)
        && let Some(folder) = writable
        && let Ok(place) = fs::canonicalize(folder)
    {
        plan.links_on_the_way(folder)?;
        plan.keep(place, true)?;
    }
    for path in needed(role) {
        let Ok(place) = fs::canonicalize(&path) else { continue };
        if place.is_dir() {
            continue;
        }
        plan.links_on_the_way(&path)?;
        plan.keep(place, false)?;
    }
    Ok(plan)
}

/// Makes the folder `path` and the folders on the way to it, for the
/// helper alone.
fn make_folder(path: &Path) -> Result<(), String> {
    DirBuilder::new().recursive(true).mode(PRIVATE_MODE).create(path).map_err(|error| format!("cannot make {}: {error}", path.display()))
}

/// Makes the folders on the way to `path`.
fn make_parent(path: &Path) -> Result<(), String> {
    path.parent().map_or(Ok(()), make_folder)
}

/// An empty private file system mounted on the folder `place`, made if it
/// is not there, with the file system's `options`.
fn private(place: &Path, options: &str) -> Result<(), String> {
    make_folder(place)?;
    mount("tmpfs", place, "tmpfs", PRIVATE_FLAGS, Some(options)).map_err(|error| format!("cannot cover {}: {error}", place.display()))
}

/// Makes in the new root, now the root, what `held` holds, each where the
/// host has it, a folder before what lies in it. What lies within a mount
/// of the host's is there already, as the host has it, and is not made
/// again; a private folder is mounted wherever it lies, so nothing beneath
/// it shows through.
fn build(held: BTreeMap<PathBuf, Held>) -> Result<(), String> {
    let covered_options = format!("size={PRIVATE_BYTES},nr_inodes={PRIVATE_ENTRIES},mode={PRIVATE_MODE:o}");
    // Every mount made so far, by where, and whether it is the host's.
    let mut made: Vec<(PathBuf, bool)> = Vec::new();
    for (place, held) in held {
        let within_the_hosts =
            made.iter().filter(|(outer, _)| place.starts_with(outer)).max_by_key(|(outer, _)| outer.components().count()).is_some_and(|(_, host)| *host);
        match held {
            Held::Covered => {
                private(&place, &covered_options)?;
                made.push((place, false));
            }
            Held::Link(_) | Held::Mount { .. } if within_the_hosts => {}
            Held::Link(target) => {
                make_parent(&place)?;
                std::os::unix::fs::symlink(&target, &place).map_err(|error| format!("cannot link {}: {error}", place.display()))?;
            }
            Held::Mount { tree, folder, written } => {
                if folder {
                    make_folder(&place)?;
                } else {
                    make_parent(&place)?;
                    File::create(&place).map_err(|error| format!("cannot make {}: {error}", place.display()))?;
                }
                if !written {
                    read_only(tree.as_raw_fd(), c"", libc::AT_EMPTY_PATH | libc::AT_RECURSIVE)
                        .map_err(|error| format!("cannot make {} read-only: {error}", place.display()))?;
                }
                attach(&tree, &place).map_err(|error| format!("cannot mount {}: {error}", place.display()))?;
                made.push((place, true));
            }
        }
    }
    Ok(())
}

/// Mounts an empty private file system on [`STAGING`] and makes it the
/// root, the old root then taken away (`umount2(2)`, detached), as
/// `pivot_root(2)` shows for a new root and an old one in one folder
/// (`pivot_root(".", ".")`). Every process of this mount namespace whose
/// root was the old one has the new one: the helper, and the waiter of its
/// process namespace (`processes`), which reads nothing.
fn enter() -> Result<(), String> {
    let staging = Path::new(STAGING);
    let options = format!("size={ROOT_BYTES},nr_inodes={ROOT_ENTRIES},mode={PRIVATE_MODE:o}");
    mount("tmpfs", staging, "tmpfs", PRIVATE_FLAGS, Some(&options)).map_err(|error| format!("cannot make it on {STAGING}: {error}"))?;
    std::env::set_current_dir(staging).map_err(|error| format!("cannot enter {STAGING}: {error}"))?;
    let here = c".";
    // SAFETY: pivot_root takes two NUL-terminated paths, here both the
    // literal, alive for the call.
    checked(unsafe { libc::syscall(libc::SYS_pivot_root, here.as_ptr(), here.as_ptr()) }).map_err(|error| format!("cannot make it the root: {error}"))?;
    // SAFETY: umount2 takes a NUL-terminated path, the literal, alive for
    // the call, and flags.
    checked(libc::c_long::from(unsafe { libc::umount2(here.as_ptr(), libc::MNT_DETACH) }))
        .map_err(|error| format!("cannot take the old root away: {error}"))?;
    std::env::set_current_dir("/").map_err(|error| format!("cannot enter it: {error}"))
}

/// Starts the helper in a root of its own (DEC-7610), empty but for what
/// [`plan`] says, read-only but for the folders it writes. Called, for a
/// role that reads `/proc`, as the first process of its own process
/// namespace, once that namespace's `/proc` is mounted (`processes`), which
/// the new root holds as it is; and for every role before Landlock, which
/// forbids mounting and whose rules are made on the new root's paths. Any
/// step that fails is the error, and the helper does not run (decision 58).
pub(super) fn own_root(role: Role, writable: Option<&Path>) -> Result<(), String> {
    // The helper's mounts stay its own, and none of the system's later ones
    // reach it; `pivot_root(2)` also refuses a shared old root or parent of
    // the new one.
    mount("none", Path::new("/"), "", libc::MS_REC | libc::MS_PRIVATE, None).map_err(|error| format!("cannot make its mounts private: {error}"))?;
    let Plan { held, shown } = plan(role, writable)?;
    enter().map_err(|error| format!("its new root: {error}"))?;
    build(held)?;
    // Nothing more is made in it: the root itself becomes read-only, the
    // mounts in it keeping their own.
    read_only(libc::AT_FDCWD, c"/", 0).map_err(|error| format!("cannot make its root read-only: {error}"))?;
    let missing: Vec<String> = shown.iter().filter(|path| !path.exists()).map(|path| path.display().to_string()).collect();
    if missing.is_empty() { Ok(()) } else { Err(format!("its new root lacks paths it may read: {}", missing.join(", "))) }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test")]
mod tests {
    use super::*;

    /// DEC-7610: the links on the way to a path are found where they are,
    /// their folders resolved, with what they hold, relative or absolute,
    /// so the new root can hold the same; a loop of links is refused as the
    /// kernel refuses it (`ELOOP`).
    #[test]
    fn the_links_on_the_way_to_a_path_are_found_where_they_are() {
        let base = std::env::temp_dir().join(format!("confine-links-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("real/inner")).unwrap();
        std::os::unix::fs::symlink("real", base.join("near")).unwrap();
        std::os::unix::fs::symlink(base.join("near"), base.join("far")).unwrap();
        std::os::unix::fs::symlink("loop-b", base.join("loop-a")).unwrap();
        std::os::unix::fs::symlink("loop-a", base.join("loop-b")).unwrap();
        let resolved = fs::canonicalize(&base).unwrap();
        // Any link on the way to the temporary folder itself is the
        // system's, and left out.
        let found: Vec<(PathBuf, PathBuf)> = links_on(&base.join("far/inner")).unwrap().into_iter().filter(|(place, _)| place.starts_with(&resolved)).collect();
        assert_eq!(found, [(resolved.join("far"), base.join("near")), (resolved.join("near"), PathBuf::from("real"))]);
        assert_eq!(links_on(&base.join("loop-a")).unwrap_err().raw_os_error(), Some(libc::ELOOP));
        fs::remove_dir_all(&base).unwrap();
    }
}
