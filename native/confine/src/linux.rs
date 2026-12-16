//! A helper's self-confinement on Linux, in the order that lets each
//! layer be set up before the next forbids setting things up:
//!
//! 1. No new privileges, so no program it might start could gain any,
//!    and no indirect-branch speculation (TODO-8326).
//! 2. For every helper, an empty network namespace:
//!    nothing to connect to at all, the network processes using only the
//!    sockets the broker hands them (DEC-7502); a process namespace of its
//!    own, in which it is alone (DEC-7471 item 6; every role since
//!    TODO-8326); for the interface and the sound helper, which open local
//!    sockets, that namespace's own `/proc`, which shows no other process,
//!    and then a root of their own, empty but for the paths they are permitted and
//!    the sockets they need, so that no other socket is there to connect
//!    to (DEC-7610; before it, decision 86 covered only `/run` and `/tmp`);
//!    and for every other role a root of its own too, empty but for the
//!    folder it writes, so that no file of the host's is there to name,
//!    open or change (TODO-8324, DEC-8322).
//! 3. Landlock, all of what [`landlock::LANDLOCK_ABI`] can say: the directories the
//!    helper may read (none for a decoder) and no TCP for one with no
//!    network.
//! 4. A seccomp system-call filter: no starting programs, no tracing, no
//!    mounting, no change to a file's mode, owner, times or extended
//!    attributes (TODO-8324), no kernel interfaces a helper has no use for, sockets
//!    only of the families its role needs, and for the script host no
//!    memory made executable (DEC-7699 item 1). A denylist rather than an
//!    allowlist, so a new C library or kernel release cannot stop a helper
//!    from running.
//!
//! Every layer is required (decision 58: security is never weakened or
//! downgraded): a machine that cannot give one, such as a kernel without
//! that Landlock, a distribution that forbids unprivileged user
//! namespaces, or an architecture with no filter, gets an error and no
//! process, never a process with less.

use std::path::Path;

use crate::{Report, Role};

mod allowed;
pub use allowed::REFUSED_EXIT;
pub mod display;
pub(crate) mod image;
mod landlock;
mod namespace;
mod paths;
pub mod probe;
mod processes;
mod runtime;
pub mod scheduling;
mod seccomp;

/// Confines the calling process as `role` says, every layer or none: the
/// first that cannot be applied is the error, and the process must end
/// (decision 58).
pub(crate) fn apply(role: Role, writable: Option<&Path>) -> Result<Report, String> {
    let mut report = Report::default();
    // First, while nothing has been read: the memory of a script host, a
    // decoder and a web client is held to its role's bound by the kernel
    // (`script-api.md` section 11.1; TODO-7601), the web client's by the
    // mode its arguments name.
    let arguments: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if let Some(bytes) = role.memory_limit(&arguments) {
        crate::unix::limit_memory(bytes).map_err(|error| format!("cannot limit its memory: {error}"))?;
        report.layers.push(String::from("memory limit"));
    }
    // Before the process namespace's fork, so that the waiter has it too:
    // no indirect-branch speculation (TODO-8326, DEC-8322; `sandboxing.md`
    // section 9.14).
    namespace::no_indirect_branch_speculation().map_err(|error| format!("cannot disable indirect-branch speculation: {error}"))?;
    // Before anything is read: no more precedence than its role needs,
    // whatever the user's own limits grant (DEC-8106).
    let (priority, nice_limit) = crate::broker::realtime::precedence_ceilings(role);
    scheduling::cap_own_precedence(priority, nice_limit, crate::broker::realtime::REALTIME_BOUND_US)
        .map_err(|error| format!("cannot bound its precedence: {error}"))?;
    namespace::no_new_privileges().map_err(|error| format!("cannot refuse new privileges: {error}"))?;
    // Every helper: the network processes use the sockets the broker hands
    // them, which live in the broker's namespace (DEC-7502); and a process
    // namespace of its own (TODO-8326).
    namespace::network_namespace().map_err(|error| format!("cannot make an empty network namespace: {error}"))?;
    report.layers.push(String::from("network namespace"));
    // After the namespaces, whose change of credentials could otherwise
    // clear it.
    namespace::end_with_parent().map_err(|error| format!("cannot end with its parent: {error}"))?;
    // Before Landlock, which forbids mounting (DEC-7471 item 6).
    processes::own_processes().map_err(|error| format!("cannot make its own process namespace: {error}"))?;
    report.layers.push(String::from("process namespace"));
    // After its own `/proc`, which the new root takes as it is, so that no
    // `/proc` of the host's is in it; and before Landlock, which forbids
    // mounting and whose rules are made on the new root's paths (DEC-7610).
    // Every role: what it reads of the host, and its `/proc`, is mounted
    // in it, and nothing else is there (TODO-8324).
    runtime::own_root(role, writable).map_err(|error| format!("cannot make its own root: {error}"))?;
    report.layers.push(String::from("own root"));
    // Once nothing more is mounted or made (TODO-8325).
    namespace::drop_capabilities().map_err(|error| format!("cannot drop its capabilities: {error}"))?;
    namespace::not_dumpable().map_err(|error| format!("cannot stop being dumpable: {error}"))?;
    landlock::landlock(role, writable).map_err(|error| format!("cannot apply Landlock: {error}"))?;
    report.layers.push(String::from("Landlock"));
    let arch = seccomp::architecture().ok_or("no system-call filter exists for this architecture")?;
    seccomp::seccomp(role, arch).map_err(|error| format!("cannot apply the system-call filter: {error}"))?;
    report.layers.push(String::from("seccomp"));
    Ok(report)
}

/// The confinement of the process that waits for a helper in its own
/// process namespace (`processes`): a decoder's, as it reads nothing and
/// connects nowhere.
fn confine_waiter() -> Result<(), String> {
    namespace::drop_capabilities()?;
    namespace::not_dumpable()?;
    landlock::landlock(Role::Decoder, None)?;
    let arch = seccomp::architecture().ok_or("no system-call filter exists for this architecture")?;
    seccomp::seccomp(Role::Decoder, arch)
}
