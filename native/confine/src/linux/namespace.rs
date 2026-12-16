//! The first two layers: no new privileges, and an empty network
//! namespace, with a mount namespace of the helper's own; and the helper's
//! end with its parent's.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "file access: the confinement's own setup: the new namespace's identity maps (DEC-7471 item 1)"
)]
#![expect(unsafe_code, reason = "the C library calls for the namespaces and no-new-privileges (requirement 10.12)")]

/// No new privileges: nothing started from here on can gain any, and
/// Landlock and seccomp require it.
pub(super) fn no_new_privileges() -> Result<(), String> {
    // SAFETY: prctl with PR_SET_NO_NEW_PRIVS takes integer arguments only
    // and touches no memory of ours.
    let result = unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) };
    if result == 0 { Ok(()) } else { Err(std::io::Error::last_os_error().to_string()) }
}

/// An empty network namespace, if the kernel lets an unprivileged process
/// make one: the process is then alone on a network with nothing on it.
/// A mount namespace of its own comes with it, in which the interface and
/// the sound helper cover the system's sockets (decision 86, `runtime`).
/// The user namespace that makes that possible maps the user to
/// themselves, so the sound server and the display still see who is
/// connecting; unmapped, the process would be "nobody" to them, and
/// `PipeWire` drops such a client. A process namespace too, for every role
/// (TODO-8326), which the caller's next child is the first process of
/// (`processes`, DEC-7471 item 6).
pub(super) fn network_namespace() -> Result<(), String> {
    // SAFETY: these take no pointers and read the process's own ids.
    let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
    // In one call, so the new user namespace owns the others and the
    // process may then mount a `/proc` of its process namespace
    // (`user_namespaces(7)`).
    // SAFETY: unshare takes flags only; the process has one thread here,
    // which CLONE_NEWUSER requires.
    let result = unsafe { libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET | libc::CLONE_NEWNS | libc::CLONE_NEWPID) };
    if result != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // user_namespaces(7): setgroups must be denied before an unprivileged
    // process may write its own group map.
    std::fs::write("/proc/self/setgroups", "deny").map_err(|error| format!("setgroups: {error}"))?;
    std::fs::write("/proc/self/uid_map", format!("{uid} {uid} 1")).map_err(|error| format!("uid_map: {error}"))?;
    std::fs::write("/proc/self/gid_map", format!("{gid} {gid} 1")).map_err(|error| format!("gid_map: {error}"))?;
    Ok(())
}

/// `_LINUX_CAPABILITY_VERSION_3` (`include/uapi/linux/capability.h`): the
/// version of `capget(2)` and `capset(2)` with two 32-bit words per set.
const CAPABILITY_VERSION_3: u32 = 0x2008_0522;

/// `struct __user_cap_header_struct` (`include/uapi/linux/capability.h`).
#[repr(C)]
struct CapabilityHeader {
    /// [`CAPABILITY_VERSION_3`].
    version: u32,
    /// The process, 0 for the caller.
    pid: libc::c_int,
}

/// `struct __user_cap_data_struct` (`include/uapi/linux/capability.h`):
/// one 32-bit word of each set; version 3 takes two.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CapabilityData {
    /// The effective set's word.
    effective: u32,
    /// The permitted set's word.
    permitted: u32,
    /// The inheritable set's word.
    inheritable: u32,
}

/// Drops every capability the helper holds in its own user namespace
/// (TODO-8325, DEC-8322; `sandboxing.md` section 9.13): the bounding set,
/// the ambient set, and the effective, permitted and inheritable sets, so
/// that nothing the helper does from here on is privileged even within its
/// own namespaces: no mount, no namespace, no change of identity, no raw
/// socket. Called once the namespaces and the own root are made, which
/// need them, and before Landlock and seccomp.
pub(super) fn drop_capabilities() -> Result<(), String> {
    // The bounding set, each capability from the first until the kernel
    // knows no more (`PR_CAPBSET_READ` fails with EINVAL past the last).
    let mut capability: libc::c_ulong = 0;
    loop {
        // SAFETY: prctl with PR_CAPBSET_READ takes integers only.
        let present = unsafe { libc::prctl(libc::PR_CAPBSET_READ, capability, 0, 0, 0) };
        if present < 0 {
            break;
        }
        // SAFETY: as above, with PR_CAPBSET_DROP.
        if present == 1 && unsafe { libc::prctl(libc::PR_CAPBSET_DROP, capability, 0, 0, 0) } != 0 {
            return Err(format!("cannot drop capability {capability} from its bounding set: {}", std::io::Error::last_os_error()));
        }
        capability = capability.checked_add(1).ok_or("more capabilities than a number holds")?;
    }
    // SAFETY: prctl with PR_CAP_AMBIENT takes integers only.
    if unsafe { libc::prctl(libc::PR_CAP_AMBIENT, libc::PR_CAP_AMBIENT_CLEAR_ALL, 0, 0, 0) } != 0 {
        return Err(format!("cannot clear its ambient capabilities: {}", std::io::Error::last_os_error()));
    }
    let mut header = CapabilityHeader { version: CAPABILITY_VERSION_3, pid: 0 };
    let empty = [CapabilityData::default(); 2];
    // SAFETY: capset reads the header and the two data records, alive for
    // the call.
    if unsafe { libc::syscall(libc::SYS_capset, &raw mut header, empty.as_ptr()) } != 0 {
        return Err(format!("cannot drop its capabilities: {}", std::io::Error::last_os_error()));
    }
    Ok(())
}

/// The helper is not dumpable (TODO-8325): no core file of its memory is
/// written when it crashes, which would hold what it read of a channel,
/// and the processes of other users cannot attach to it; the broker, which
/// owns the helper's user namespace, still reads its `/proc` entries.
pub(super) fn not_dumpable() -> Result<(), String> {
    // SAFETY: prctl with PR_SET_DUMPABLE takes integers only.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error().to_string()) }
}

/// `PR_SET_SPECULATION_CTRL` and `PR_GET_SPECULATION_CTRL`
/// (`include/uapi/linux/prctl.h`), `PR_SPEC_INDIRECT_BRANCH`, and
/// `PR_SPEC_FORCE_DISABLE`, which a later call cannot undo.
const SET_SPECULATION: libc::c_int = 53;
/// See [`SET_SPECULATION`].
const INDIRECT_BRANCH: libc::c_ulong = 1;
/// See [`SET_SPECULATION`].
const FORCE_DISABLE: libc::c_ulong = 1 << 3;

/// No speculation of indirect branches in this process from now on, for
/// good (TODO-8326; `Documentation/userspace-api/spec_ctrl.rst`): another
/// process on the same core cannot then steer this one's speculative
/// execution to leak what it holds. A processor that is not affected, or a
/// kernel that offers no control (EINVAL, ENXIO), has nothing to disable.
pub(super) fn no_indirect_branch_speculation() -> Result<(), String> {
    // SAFETY: prctl with PR_SET_SPECULATION_CTRL takes integers only.
    if unsafe { libc::prctl(SET_SPECULATION, INDIRECT_BRANCH, FORCE_DISABLE, 0, 0) } == 0 {
        return Ok(());
    }
    let error = std::io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::EINVAL | libc::ENXIO) => Ok(()),
        _ => Err(error.to_string()),
    }
}

/// The helper is killed when its parent, the broker, ends, however it
/// ends (finding F-34): otherwise a helper of a broker that crashed lives
/// on, reparented, with its sandbox but with no one to end it. The signal
/// is sent when the thread that started the helper ends; the broker
/// starts every helper from its one serving thread. A parent that ended
/// before the signal was set would leave the helper reparented already,
/// so the parent is read before and after: a change means it ended. A
/// parent that ended even before the first read is seen by the number its
/// parent gave it at its start ([`crate::broker::PARENT_VARIABLE`]), which
/// is then not its parent's (TODO-1278 item 2).
pub(super) fn end_with_parent() -> Result<(), String> {
    // SAFETY: getppid takes no arguments.
    let parent = unsafe { libc::getppid() };
    // SAFETY: prctl with PR_SET_PDEATHSIG takes integer arguments only.
    let result = unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) };
    if result != 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // SAFETY: as above.
    let now = unsafe { libc::getppid() };
    let given = std::env::var(crate::broker::PARENT_VARIABLE).ok().and_then(|number| number.parse::<libc::pid_t>().ok());
    parent_unchanged(parent, now, given)
}

/// Whether the parent read before the signal was set, `before`, is still
/// the parent, `now`, and is the one its parent named, `given`, if any.
fn parent_unchanged(before: libc::pid_t, now: libc::pid_t, given: Option<libc::pid_t>) -> Result<(), String> {
    if now != before || given.is_some_and(|given| given != now) { Err(String::from("its parent ended before it was confined")) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::parent_unchanged;

    /// TODO-1278 item 2, finding F-34: a helper whose parent ended before
    /// it first read its parent is reparented already, so its parent is
    /// not the one that started it and named itself; it refuses to run.
    /// On the code before, only a change between the two reads was seen.
    #[test]
    fn a_parent_that_ended_before_the_first_look_is_seen() {
        const BROKER: libc::pid_t = 4_242;
        const ADOPTER: libc::pid_t = 1;
        assert!(parent_unchanged(BROKER, BROKER, Some(BROKER)).is_ok());
        assert!(parent_unchanged(BROKER, BROKER, None).is_ok(), "a helper started by no broker, as a test starts one");
        assert!(parent_unchanged(BROKER, ADOPTER, Some(BROKER)).is_err(), "it ended between the two reads");
        assert!(parent_unchanged(ADOPTER, ADOPTER, Some(BROKER)).is_err(), "it ended before the first read");
    }
}
