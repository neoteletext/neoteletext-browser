//! The sound helper's end of its link to its instrument process
//! (DEC-7605, TODO-7590): the broker starts the instrument program beside
//! the sound helper, confined as [`crate::Role::Instruments`], and hands
//! the sound helper the instrument process's two pipes over the sound
//! helper's own channel, once, as it hands the trusted core a helper's. The
//! trusted core never sees them, so the process that parses a page's
//! instruments is reached only by the sound helper, and the sound helper,
//! which holds the sound server's socket, parses nothing of a page's.

use std::fs::File;
use std::io;

use super::wire::{Reply, decode_reply};
use super::{CHANNEL_VARIABLE, Channel};
use crate::Report;

/// The sound helper's ends of its instrument process's pipes.
#[derive(Debug)]
pub struct InstrumentsLink {
    /// What the sound helper writes: the instrument process's standard
    /// input.
    pub requests: File,
    /// What it reads: the instrument process's standard output.
    pub replies: File,
    /// How the instrument process was confined.
    pub report: Report,
}

/// Takes the link to its instrument process that the broker hands the
/// sound helper on its own channel, at its start; the channel is closed
/// once it has been taken.
///
/// # Errors
/// When this process has no channel to the broker (a sound helper started
/// by a test, not a broker), the broker could not start the instrument
/// process and said why, or what came was not the link.
pub fn instruments_link() -> io::Result<InstrumentsLink> {
    let value = std::env::var(CHANNEL_VARIABLE).map_err(|_| io::Error::other("no channel to the broker"))?;
    let mut channel = Channel::inherited(&value)?;
    let (kind, payload, pipes) = channel.receive_reply()?;
    match decode_reply(kind, payload)? {
        Reply::Spawned { report, .. } => {
            let mut pipes = pipes.into_iter();
            let (Some(requests), Some(replies), None) = (pipes.next(), pipes.next(), pipes.next()) else {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "an instrument process without its two pipes"));
            };
            Ok(InstrumentsLink { requests, replies, report: Report { layers: vec![report] } })
        }
        Reply::Failed(reason) => Err(io::Error::other(reason)),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "an unexpected message on the channel to the broker")),
    }
}
