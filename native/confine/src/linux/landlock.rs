//! Landlock: the paths a role reads and writes, and its TCP, enforced
//! whole or not at all (decision 58).
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "file access: the confinement's own rules: which allowed paths are folders (DEC-7471 item 1)"
)]

use landlock::{ABI, Access, AccessFs, AccessNet, CompatLevel, Compatible, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus};
use std::path::Path;

use super::paths::{SOUND_DEVICES, readable};
use crate::Role;

/// The Landlock the rules are written for (kernel 6.10 and later); a
/// kernel that cannot enforce all of it is refused (decision 58).
pub(super) const LANDLOCK_ABI: ABI = ABI::V5;

/// Read access to `path`: a file cannot be given a directory's rights, so
/// a file is given only the read rights a file has. Asked for on a file,
/// a directory's rights would leave the ruleset enforced only in part.
fn read_access(path: &Path, abi: ABI) -> landlock::BitFlags<AccessFs> {
    if path.is_dir() { AccessFs::from_read(abi) } else { AccessFs::from_read(abi) & AccessFs::from_file(abi) }
}

/// What a role may do in the folder it writes, never all of what Landlock
/// can say (finding P06-1 of the 3 December 2026 review, TODO-7592 step 3):
/// no role may make a FIFO, a socket, or a character or block device
/// anywhere. A FIFO named `manifest` that a compromised updater left in its
/// staging folder blocked the launcher's every start.
///
/// - The trusted core in its settings folder and the updater in its staging
///   folder make folders and plain files, write, rename and remove them:
///   everything but the four rights that make a special file.
/// - The sound helper only opens the sound devices that are there, for
///   reading and writing, and drives them with `ioctl` (ALSA's direct
///   output): Landlock 5's right over `ioctl` on a device opened under the
///   rule is kept, and it makes, removes and renames nothing.
fn write_access(role: Role, abi: ABI) -> landlock::BitFlags<AccessFs> {
    match role {
        Role::Sound => AccessFs::ReadFile | AccessFs::WriteFile | AccessFs::IoctlDev,
        Role::Core | Role::Updater | Role::Interface | Role::Decoder | Role::Script | Role::Instruments | Role::Network => {
            AccessFs::from_all(abi) & !(AccessFs::MakeFifo | AccessFs::MakeSock | AccessFs::MakeChar | AccessFs::MakeBlock)
        }
    }
}

/// Landlock: the readable paths, the sound devices for the sound helper,
/// the core's settings folder or the updater's staging folder written, each
/// with only the rights of [`write_access`], and no TCP for any role (the
/// updater's one port went with DEC-7502: the broker connects for it),
/// every one of them enforced or none (decision 58). The interface writes
/// no folder: the shared memory folder it had was for the image it shared
/// with the X server, and X11 is not supported (DEC-7604).
pub(super) fn landlock(role: Role, writable: Option<&Path>) -> Result<(), String> {
    let abi = LANDLOCK_ABI;
    let mut ruleset =
        Ruleset::default().set_compatibility(CompatLevel::HardRequirement).handle_access(AccessFs::from_all(abi)).map_err(|error| error.to_string())?;
    ruleset = ruleset.handle_access(AccessNet::from_all(abi)).map_err(|error| error.to_string())?;
    let mut created = ruleset.create().map_err(|error| error.to_string())?;
    for path in readable(role) {
        let Ok(fd) = PathFd::new(&path) else { continue };
        created = created.add_rule(PathBeneath::new(fd, read_access(&path, abi))).map_err(|error| error.to_string())?;
    }
    let written = match role {
        Role::Sound => Some(Path::new(SOUND_DEVICES)),
        Role::Core | Role::Updater => writable,
        Role::Interface | Role::Decoder | Role::Script | Role::Instruments | Role::Network => None,
    };
    if let Some(folder) = written
        && let Ok(fd) = PathFd::new(folder)
    {
        created = created.add_rule(PathBeneath::new(fd, write_access(role, abi))).map_err(|error| error.to_string())?;
    }
    let status = created.restrict_self().map_err(|error| error.to_string())?;
    enforced(&status.ruleset)
}

/// Only a ruleset the kernel enforces whole is a sandbox (decision 58).
fn enforced(status: &RulesetStatus) -> Result<(), String> {
    match status {
        RulesetStatus::FullyEnforced => Ok(()),
        RulesetStatus::PartiallyEnforced => Err(String::from("this kernel enforces only part of the rules (Landlock 5, Linux 6.10, is needed)")),
        RulesetStatus::NotEnforced => Err(String::from("this kernel has no Landlock (Landlock 5, Linux 6.10, is needed)")),
    }
}
