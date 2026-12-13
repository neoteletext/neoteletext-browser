//! Passing open files between processes on macOS and Linux: a message on
//! a local-domain socket carries descriptors with it (`SCM_RIGHTS`,
//! `unix(7)`). The broker passes the trusted core the pipes of each helper
//! it starts this way. The standard library's ancillary-data interface is
//! not yet stable, so the two system calls are made here. And the local
//! time zone's offset, which the standard library does not offer, from
//! the C library's own `localtime_r`.

use std::io;
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};

use crate::broker::connect::CONNECTOR_VARIABLE;
use crate::broker::{CHANNEL_VARIABLE, PARENT_VARIABLE};
use crate::relay::relay;
use crate::{Process, Report, Spawn};

mod channel;
mod connector;
mod descriptors;
mod hang_up;
mod limits;
mod machine_memory;
#[cfg(target_os = "linux")]
mod memory;
#[cfg(target_os = "macos")]
mod memory_bound;
mod opening;
mod own_time;
mod readable;
mod termination;
mod time;
#[cfg(target_os = "macos")]
pub(crate) mod usage;

pub(crate) use channel::Channel;
pub(crate) use connector::{ClientEnd, ConnectorEnd, Handed, Received};
#[cfg(test)]
pub(crate) use descriptors::inheritable_copy;
#[cfg(test)]
pub(crate) use descriptors::open_descriptors;
pub(crate) use descriptors::{hold_only, receive, send, take_inherited};
pub(crate) use hang_up::wait_for_hang_up;
pub use limits::{DESCRIPTORS_NEEDED, raise_descriptor_limit};
pub(crate) use machine_memory::physical_memory;
#[cfg(target_os = "linux")]
pub(crate) use memory::limit_memory;
#[cfg(target_os = "macos")]
pub(crate) use memory_bound::Bounded;
pub use opening::{Opening, create_in, open_without_links, opened_path};
pub(crate) use own_time::processor_time;
pub use readable::wait_readable;
pub use termination::{TERMINATION_SIGNALS, termination_requests};
pub(crate) use time::local_offset;
#[cfg(target_os = "macos")]
pub(crate) use usage::processor_time_us;

/// The command that runs a helper: under its profile on macOS; as it is
/// on Linux, where it confines itself at its start.
// On macOS the profile is built from `getconf` and can fail; on Linux
// the command is just the program, so nothing here fails.
#[cfg_attr(not(target_os = "macos"), allow(clippy::unnecessary_wraps, reason = "fallible on macOS, where the profile is read from getconf"))]
fn command(spawn: &Spawn<'_>) -> io::Result<Command> {
    #[cfg(target_os = "macos")]
    let command = crate::macos::command(spawn).map_err(io::Error::other)?;
    #[cfg(not(target_os = "macos"))]
    let command = {
        let mut command = Command::new(spawn.program);
        command.args(spawn.arguments);
        command
    };
    Ok(command)
}

/// Has this process pass on what `child` writes to its standard error,
/// which is a pipe and never this process's own (finding P03-4 of the 3
/// December 2026 review, TODO-7597 section 1): started from a terminal, a
/// helper that inherited standard error held the user's terminal, could
/// make itself its foreground (`TIOCSPGRP`, which no filter of terminal
/// requests can be trusted to list whole) and read what the user typed
/// next. A child that cannot be relayed is ended, not left with a pipe
/// nobody reads.
fn relay_standard_error(child: &mut Child) -> io::Result<()> {
    let Some(pipe) = child.stderr.take() else { return Ok(()) };
    if let Err(error) = relay(pipe) {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok(())
}

/// Starts a helper, confined as its role says, with its pipes; standard
/// error is a pipe this process relays to its own ([`relay_standard_error`]).
pub(crate) fn spawn(spawn: &Spawn<'_>) -> io::Result<Process> {
    let mut command = command(spawn)?;
    command.env_clear();
    for (name, value) in spawn.environment {
        command.env(name, value);
    }
    command.env(PARENT_VARIABLE, std::process::id().to_string());
    // The interface's own channel to the broker (DEC-1551 item 3), and the
    // sound helper's, on which it is handed its instrument process's pipes
    // (DEC-7605): its end kept across the start, its number named in its
    // environment. A network helper's connector channel (DEC-7502 item 1)
    // likewise: no role has both.
    let variable = if spawn.role.has_broker_channel() {
        Some(CHANNEL_VARIABLE)
    } else if spawn.role.is_connected_by_the_broker() {
        Some(CONNECTOR_VARIABLE)
    } else {
        None
    };
    let channel = match variable {
        Some(variable) => {
            let (ours, theirs) = UnixStream::pair()?;
            command.env(variable, theirs.as_raw_fd().to_string());
            Some((ours, theirs))
        }
        None => None,
    };
    let kept = channel.as_ref().map(|(_, theirs)| theirs.as_raw_fd());
    // A shared image (TODO-7704), kept across the start in the same way,
    // and named with its identity in the helper's environment. Only Linux
    // makes one; elsewhere `kept` is the channel's alone, and a binding
    // that only Linux changes would be an unused `mut` there.
    #[cfg(target_os = "linux")]
    let kept = match spawn.image {
        Some(image) => {
            if kept.is_some() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "a helper with a channel to the broker is given no shared image"));
            }
            let (number, value) = image.given();
            command.env(crate::SHARED_IMAGE_VARIABLE, value);
            Some(number)
        }
        None => kept,
    };
    #[cfg(not(target_os = "linux"))]
    let _ = spawn.image;
    hold_only(&mut command, kept);
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    relay_standard_error(&mut child)?;
    #[cfg(target_os = "macos")]
    let bound = hold_memory(&mut child, spawn)?;
    #[cfg(target_os = "macos")]
    let report = {
        let mut layers = vec![String::from("sandbox-exec")];
        if bound.is_some() {
            layers.push(String::from(MEMORY_BOUND_LAYER));
        }
        Report { layers }
    };
    #[cfg(not(target_os = "macos"))]
    let report = Report { layers: vec![String::from("confines itself at its start")] };
    let mut process = Process::new(child.stdin.take(), child.stdout.take(), child, report);
    #[cfg(target_os = "macos")]
    {
        process.memory_bound = bound;
    }
    // Their end closes here: the helper holds its own.
    if let Some((ours, _theirs)) = channel {
        if spawn.role.has_broker_channel() {
            process.broker_side = Some(Channel::new(ours));
        } else {
            process.connector_side = Some(ConnectorEnd::new(ours));
        }
    }
    Ok(process)
}

/// How a helper held to its memory bound by its parent reports it.
#[cfg(target_os = "macos")]
pub(crate) const MEMORY_BOUND_LAYER: &str = "memory bound, held by its parent";

/// Holds a helper of a role with a memory bound to it from outside, on
/// macOS, where it cannot set one on itself (`memory_bound`; DEC-7828).
/// A helper whose bound cannot be held is ended, never left running
/// without it (decision 58).
#[cfg(target_os = "macos")]
fn hold_memory(child: &mut Child, spawn: &Spawn<'_>) -> io::Result<Option<Bounded>> {
    let Some(bytes) = spawn.role.memory_limit(spawn.arguments) else { return Ok(None) };
    Bounded::start(child.id(), bytes, spawn.role.name()).map(Some).inspect_err(|_| {
        let _ = child.kill();
        let _ = child.wait();
    })
}

/// Starts the trusted core confined, its standard input the broker's
/// socket to it, and its standard error a pipe the broker relays, as a
/// helper's is.
pub(crate) fn start_core(spawn: &Spawn<'_>) -> io::Result<(Process, Channel)> {
    let (ours, theirs) = UnixStream::pair()?;
    let mut command = command(spawn)?;
    command.env_clear();
    for (name, value) in spawn.environment {
        command.env(name, value);
    }
    command.env(PARENT_VARIABLE, std::process::id().to_string());
    hold_only(&mut command, None);
    let mut child = command.stdin(Stdio::from(OwnedFd::from(theirs))).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
    relay_standard_error(&mut child)?;
    #[cfg(target_os = "macos")]
    let report = Report { layers: vec![String::from("sandbox-exec")] };
    #[cfg(not(target_os = "macos"))]
    let report = Report { layers: vec![String::from("confines itself at its start")] };
    let process = Process::new(None, None, child, report);
    Ok((process, Channel::new(ours)))
}
