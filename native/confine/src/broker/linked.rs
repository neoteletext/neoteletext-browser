//! The sound helper's end of its links to its instrument processes
//! (DEC-7605, TODO-7590; DEC-7773 item 2): on the trusted core's request
//! the broker starts the instrument program, confined as
//! [`crate::Role::Instruments`], one for each channel identity whose views
//! play local sounds, and hands the sound helper each one's two pipes over
//! the sound helper's own channel, as it hands the trusted core a helper's.
//! The trusted core never sees them, so a process that parses a page's
//! instruments is reached only by the sound helper, and the sound helper,
//! which holds the sound server's socket, parses nothing of a page's.

use std::collections::BTreeMap;
use std::fs::File;
use std::io;

use super::wire::{Reply, decode_reply};
use super::{CHANNEL_VARIABLE, Channel, MAX_HELPERS};
use crate::Report;

/// The sound helper's ends of one instrument process's pipes.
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

/// The sound helper's channel to the broker, on which every instrument
/// process's pipes arrive, each under the number the broker gave it.
#[derive(Debug)]
pub struct InstrumentsLinks {
    channel: Channel,
    /// Links that arrived while another was looked for, by number, until
    /// the trusted core routes a view to them. At most [`MAX_HELPERS`]: the
    /// broker keeps no more processes alive than that.
    arrived: BTreeMap<u32, InstrumentsLink>,
}

impl InstrumentsLinks {
    /// The channel to the broker this process was started with.
    ///
    /// # Errors
    /// When this process has no channel to the broker: a sound helper
    /// started by a test, not a broker.
    pub fn inherited() -> io::Result<Self> {
        let value = std::env::var(CHANNEL_VARIABLE).map_err(|_| io::Error::other("no channel to the broker"))?;
        Ok(Self { channel: Channel::inherited(&value)?, arrived: BTreeMap::new() })
    }

    /// The link the broker handed this process as `id`. The broker hands a
    /// link before it answers the trusted core, and the core names one to
    /// this process only once answered, so it has arrived or is arriving:
    /// those handed before it are kept for the routes that will name them.
    ///
    /// # Errors
    /// When the channel ends or breaks, or more links wait than the broker
    /// could have started.
    pub fn take(&mut self, id: u32) -> io::Result<InstrumentsLink> {
        loop {
            if let Some(link) = self.arrived.remove(&id) {
                return Ok(link);
            }
            if self.arrived.len() >= MAX_HELPERS {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "more instrument processes than the broker keeps"));
            }
            let (kind, payload, pipes) = self.channel.receive_reply()?;
            let Reply::Spawned { id: number, report } = decode_reply(kind, payload)? else {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "an unexpected message on the channel to the broker"));
            };
            let mut pipes = pipes.into_iter();
            let (Some(requests), Some(replies), None) = (pipes.next(), pipes.next(), pipes.next()) else {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "an instrument process without its two pipes"));
            };
            self.arrived.insert(number, InstrumentsLink { requests, replies, report: Report { layers: vec![report] } });
        }
    }

    /// Lets the link `id` go if it arrived and was never taken: its
    /// process was ended before a view was routed to it.
    pub fn forget(&mut self, id: u32) {
        self.arrived.remove(&id);
    }
}
