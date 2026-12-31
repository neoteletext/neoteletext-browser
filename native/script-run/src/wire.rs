//! The browser's process boundaries, crossed in a run (REQ-8058 part 1,
//! TODO-8055). In the browser a page's scripts, its decoder, the trusted
//! core, the sound helper and the web client are separate processes, and
//! every message between them is written by the protocol crate's writer
//! and read by its reader on the other side, which refuses anything out
//! of its bounds. The runner keeps them all in one process, so until
//! this module it never encoded those messages, and a page whose decoder
//! made a message its own writer refused (the ReGIS demonstration's page
//! 743 on 13 December 2026, DEC-8053) passed the runner while the
//! browser's decoder exited and was started again without end.
//!
//! Every message a run's step causes to cross a boundary in the browser
//! is written here by the writer its producer uses and read back by the
//! reader its receiver uses, through the trusted core's relay where the
//! browser relays it, and the run goes on with what was read:
//!
//! - the decoder to the trusted core: voice operations, the scripts'
//!   watch list (`RulesOpen`), the scripts' reports (log lines, titles,
//!   labels, navigation, the sound keeper's asks), ReGIS and NAPLPS
//!   pictures, and a teletext page's frame at each snapshot;
//! - the trusted core to the decoder: the page's file, the page opened
//!   and shown, the scripts' sources and the channel's facts, the sound
//!   helper's metered report and refusals, and the answers to the sound
//!   keeper's asks;
//! - the script link both ways ([`HostLink`], the decoder's own end of
//!   it, with HELLO, READY, openings, sources, steps, batches, closes and
//!   FAILED), through the relay's readers on each side;
//! - the script host's requests to the web client and its answers, in
//!   the host form and the client form, through the relay's functions;
//! - the trusted core to the sound helper (every voice operation and the
//!   watch list) and the sound helper's reports back.
//!
//! A refusal on any of them is a [`Broken`] run: in the browser the
//! decoder or the sound helper ends on a message it cannot write or read
//! and is started again, and a script host ends on a broken link. A
//! message that reads back as another message than the one written is
//! broken too: the receiver would act on something the producer did not
//! say.

use protocol::decoder::{FromDecoder, ToDecoder, read_from_decoder, write_frame_to_core, write_to_core, write_to_decoder};
use protocol::script::link::{Asked, HostLink, Received};
use protocol::script::relay::{DecoderInput, DecoderOutput, HostInput, HostOutput, read_decoder_input, read_decoder_output, read_host_input, read_host_output};
use protocol::script::{Batch, ContextId, ContextOpen, FailReason, FromScriptHost, LINK_VERSION, Step, ToScriptHost};
use protocol::sound::{FromSound, ToSound, read_from_sound, read_to_sound, write_from_sound, write_to_sound};
use protocol::web::{
    FromClientFrame, FromWebClient, PARTITION_TOKEN_BYTES, PartitionToken, ToWebClient, read_to_client, relay_from_client, relay_to_client, write_from_client,
    write_request,
};

/// The tab a run's scripts are in, as the trusted core numbers it for the
/// web client: any tab but the process's own.
const TAB: u32 = 1;
/// The partition's token the trusted core gives the run's web client: a
/// run has one partition, and a token no other process sees.
const TOKEN: [u8; PARTITION_TOKEN_BYTES] = [0x5A; PARTITION_TOKEN_BYTES];

/// A run broken at a process boundary: what a refusal or a disagreement
/// was, naming the boundary, the message's kind and the protocol's error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Broken(pub String);

impl core::fmt::Display for Broken {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// A message's kind as its type names it: the variant's name, which is
/// what its `Debug` form begins with.
fn kind(message: &impl core::fmt::Debug) -> String {
    let debug = format!("{message:?}");
    debug.chars().take_while(|character| character.is_ascii_alphanumeric() || *character == '_').collect()
}

/// The boundaries a run crosses, and the decoder's end of its script link.
#[derive(Debug, Default)]
pub struct Wire {
    host: HostLink,
    /// The script host has said READY.
    ready: bool,
    /// The messages written and read back.
    pub messages: u64,
}

/// What a read of one message from bytes left: the message, or nothing,
/// and the bytes not read.
fn whole<T>(boundary: &str, what: &str, read: Result<Option<T>, String>, left: usize) -> Result<T, Broken> {
    match read {
        Ok(Some(message)) if left == 0 => Ok(message),
        Ok(Some(_)) => Err(Broken(format!("{boundary}: {what}: its reader left {left} bytes of it unread"))),
        Ok(None) => Err(Broken(format!("{boundary}: {what}: its reader read nothing"))),
        Err(error) => Err(Broken(format!("{boundary}: {what} was refused by its reader: {error}"))),
    }
}

impl From<Broken> for crate::Failure {
    fn from(broken: Broken) -> Self {
        Self { status: crate::Status::Broken, message: broken.0 }
    }
}

/// The same message read back, or the disagreement.
fn same<T: PartialEq + core::fmt::Debug>(boundary: &str, written: &T, read: T) -> Result<T, Broken> {
    if read == *written { Ok(read) } else { Err(Broken(format!("{boundary}: {} was read back as another message: {read:?}", kind(written)))) }
}

/// Every message of the script link the decoder's end wrote into `bytes`,
/// read as the trusted core reads the decoder's output and as the script
/// host reads its input.
fn link_messages(bytes: &[u8]) -> Result<Vec<ToScriptHost>, Broken> {
    const BOUNDARY: &str = "the decoder to the script host";
    let mut input = bytes;
    let mut messages = Vec::new();
    loop {
        let relayed = match read_decoder_output(&mut input) {
            Ok(None) => return Ok(messages),
            Ok(Some(DecoderOutput::ToHost(relayed))) => relayed,
            Ok(Some(DecoderOutput::Core(message))) => {
                return Err(Broken(format!("{BOUNDARY}: the link wrote {}, which the trusted core takes for its own", kind(&message))));
            }
            Err(error) => return Err(Broken(format!("{BOUNDARY}: the trusted core's relay refused what the link wrote: {error}"))),
        };
        let mut frame = relayed.frame();
        let read = read_host_input(&mut frame).map_err(|error| error.to_string());
        match whole(BOUNDARY, "a message of the link", read, frame.len())? {
            HostInput::Link(message) => messages.push(message),
            HostInput::Answer(answer) => {
                return Err(Broken(format!("{BOUNDARY}: the link wrote {}, which the script host takes for the web client's", kind(&answer))));
            }
        }
    }
}

impl Wire {
    /// A run's boundaries, with nothing said on them.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn counted<T>(&mut self, read: Result<T, Broken>) -> Result<T, Broken> {
        self.messages = self.messages.saturating_add(u64::from(read.is_ok()));
        read
    }

    /// A message the decoder writes to the trusted core, as the trusted
    /// core reads it.
    ///
    /// # Errors
    /// When the decoder's writer or the trusted core's reader refuses it,
    /// or it reads back as another.
    pub fn to_core(&mut self, message: &FromDecoder) -> Result<(), Broken> {
        const BOUNDARY: &str = "the decoder to the trusted core";
        let mut bytes = Vec::new();
        write_to_core(&mut bytes, message).map_err(|error| Broken(format!("{BOUNDARY}: the decoder refuses its own {}: {error}", kind(message))))?;
        let read = Self::read_decoder_bytes(BOUNDARY, &bytes)?;
        let [read] = <[FromDecoder; 1]>::try_from(read).map_err(|read| Broken(format!("{BOUNDARY}: {} was read as {} messages", kind(message), read.len())))?;
        self.counted(same(BOUNDARY, message, read).map(|_| ()))
    }

    /// The messages the decoder's own code wrote for the trusted core (the
    /// sound keeper's asks), each as the trusted core reads it.
    ///
    /// # Errors
    /// When the trusted core's reader refuses one, or one is the script
    /// link's.
    pub fn written_to_core(&mut self, bytes: &[u8]) -> Result<Vec<FromDecoder>, Broken> {
        let read = Self::read_decoder_bytes("the decoder's sound keeper to the trusted core", bytes);
        self.counted(read)
    }

    fn read_decoder_bytes(boundary: &str, bytes: &[u8]) -> Result<Vec<FromDecoder>, Broken> {
        let mut input = bytes;
        let mut messages = Vec::new();
        loop {
            match read_decoder_output(&mut input) {
                Ok(None) => return Ok(messages),
                Ok(Some(DecoderOutput::Core(message))) => messages.push(message),
                Ok(Some(DecoderOutput::ToHost(_))) => {
                    return Err(Broken(format!("{boundary}: a message of the script link where the trusted core's own was meant")));
                }
                Err(error) => return Err(Broken(format!("{boundary}: the trusted core's reader refused what the decoder wrote: {error}"))),
            }
        }
    }

    /// A teletext page's frame, as the decoder sends a whole one
    /// (`write_frame_to_core`) and the trusted core reads it.
    ///
    /// # Errors
    /// As [`Self::to_core`].
    pub fn frame(&mut self, page: u16, palette: &[[u8; 3]], screen: u8, indices: &[u8]) -> Result<(), Broken> {
        const BOUNDARY: &str = "the decoder to the trusted core";
        let mut bytes = Vec::new();
        write_frame_to_core(&mut bytes, page, palette, screen, indices)
            .map_err(|error| Broken(format!("{BOUNDARY}: the decoder refuses its own Frame: {error}")))?;
        let mut input = bytes.as_slice();
        let read = read_from_decoder(&mut input).map_err(|error| error.to_string());
        let read = whole(BOUNDARY, "Frame", read, input.len())?;
        let written = FromDecoder::Frame { page, palette: palette.to_vec(), screen, indices: indices.to_vec() };
        self.counted(same(BOUNDARY, &written, read).map(|_| ()))
    }

    /// A message the trusted core writes to the decoder, as the decoder
    /// reads its input.
    ///
    /// # Errors
    /// When the trusted core's writer or the decoder's reader refuses it,
    /// or it reads back as another.
    pub fn to_decoder(&mut self, message: &ToDecoder) -> Result<(), Broken> {
        const BOUNDARY: &str = "the trusted core to the decoder";
        let mut bytes = Vec::new();
        write_to_decoder(&mut bytes, message).map_err(|error| Broken(format!("{BOUNDARY}: the trusted core refuses its own {}: {error}", kind(message))))?;
        let mut input = bytes.as_slice();
        let read = match read_decoder_input(&mut input) {
            Ok(Some(DecoderInput::Core(read))) => Ok(Some(read)),
            Ok(Some(DecoderInput::Link(link))) => Err(format!("it was read as the script link's {}", kind(&link))),
            Ok(None) => Ok(None),
            Err(error) => Err(error.to_string()),
        };
        let read = whole(BOUNDARY, &kind(message), read, input.len())?;
        self.counted(same(BOUNDARY, message, read).map(|_| ()))
    }

    /// A message the trusted core writes to the sound helper.
    ///
    /// # Errors
    /// When either side refuses it, or it reads back as another.
    pub fn to_sound(&mut self, message: &ToSound) -> Result<(), Broken> {
        const BOUNDARY: &str = "the trusted core to the sound helper";
        let mut bytes = Vec::new();
        write_to_sound(&mut bytes, message).map_err(|error| Broken(format!("{BOUNDARY}: the trusted core refuses its own {}: {error}", kind(message))))?;
        let mut input = bytes.as_slice();
        let read = read_to_sound(&mut input).map_err(|error| error.to_string());
        let read = whole(BOUNDARY, &kind(message), read, input.len())?;
        self.counted(same(BOUNDARY, message, read).map(|_| ()))
    }

    /// A report the sound helper writes to the trusted core.
    ///
    /// # Errors
    /// When either side refuses it, or it reads back as another.
    pub fn from_sound(&mut self, message: &FromSound) -> Result<(), Broken> {
        const BOUNDARY: &str = "the sound helper to the trusted core";
        let mut bytes = Vec::new();
        write_from_sound(&mut bytes, message).map_err(|error| Broken(format!("{BOUNDARY}: the sound helper refuses its own {}: {error}", kind(message))))?;
        let mut input = bytes.as_slice();
        let read = read_from_sound(&mut input).map_err(|error| error.to_string());
        let read = whole(BOUNDARY, &kind(message), read, input.len())?;
        self.counted(same(BOUNDARY, message, read).map(|_| ()))
    }

    /// Whether the scripts have stopped for good, as the decoder's end of
    /// the link holds: nothing more is said on it.
    #[must_use]
    pub const fn link_stopped(&self) -> bool {
        self.host.stopped().is_some()
    }

    /// A context's opening and its source, as the decoder's end of the
    /// link writes them (HELLO first, then the opening and the source in
    /// pieces) and the script host reads and gathers them; the first
    /// opening is followed by the script host's READY. Gives the opening
    /// and the source the script host has.
    ///
    /// # Errors
    /// When the link refuses the opening, a reader refuses a message, or
    /// what the script host gathered is not what was written.
    pub fn open(&mut self, open: &ContextOpen, source: &[u8]) -> Result<(ContextOpen, Vec<u8>), Broken> {
        const BOUNDARY: &str = "the decoder to the script host";
        let mut bytes = Vec::new();
        self.host
            .open(&mut bytes, open, source)
            .map_err(|refusal| Broken(format!("{BOUNDARY}: the decoder's end of the link refuses the opening: {refusal}")))?;
        let (mut opened, mut gathered) = (None, Vec::new());
        for message in link_messages(&bytes)? {
            match message {
                ToScriptHost::Hello { link_version } if link_version == LINK_VERSION => {}
                ToScriptHost::ContextOpen(read) => opened = Some(*read),
                ToScriptHost::Source { context, offset, bytes } if context == open.context && usize::try_from(offset).ok() == Some(gathered.len()) => {
                    gathered.extend_from_slice(&bytes);
                }
                other => return Err(Broken(format!("{BOUNDARY}: the opening wrote {} out of its place", kind(&other)))),
            }
        }
        let opened = opened.ok_or_else(|| Broken(format!("{BOUNDARY}: the opening wrote no CONTEXT_OPEN")))?;
        let opened = same(BOUNDARY, &ToScriptHost::ContextOpen(Box::new(open.clone())), ToScriptHost::ContextOpen(Box::new(opened)))?;
        if gathered != source {
            return Err(Broken(format!("{BOUNDARY}: the script host gathered {} bytes of source, not the {} written", gathered.len(), source.len())));
        }
        if !self.ready {
            let ready = self.host_said(&FromScriptHost::Ready { link_version: LINK_VERSION, api_max: neoteletext_script::API_VERSION })?;
            match self.host.receive(ready) {
                Received::Ready { .. } => self.ready = true,
                other => return Err(Broken(format!("the script host to the decoder: READY was taken as {}", kind(&other)))),
            }
        }
        let ToScriptHost::ContextOpen(opened) = opened else { return Err(Broken(format!("{BOUNDARY}: the opening changed its kind"))) };
        self.messages = self.messages.saturating_add(1);
        Ok((*opened, gathered))
    }

    /// A step, as the decoder's end of the link writes it and the script
    /// host reads it.
    ///
    /// # Errors
    /// When the link refuses it, or a reader refuses it.
    pub fn step(&mut self, step: &Step) -> Result<Step, Broken> {
        const BOUNDARY: &str = "the decoder to the script host";
        let mut bytes = Vec::new();
        self.host
            .step(&mut bytes, step)
            .map_err(|refusal| Broken(format!("{BOUNDARY}: the decoder's end of the link refuses step {}: {refusal}", step.sequence)))?;
        let read = match <[ToScriptHost; 1]>::try_from(link_messages(&bytes)?) {
            Ok([read]) => read,
            Err(read) => return Err(Broken(format!("{BOUNDARY}: a step was written as {} messages", read.len()))),
        };
        match self.counted(same(BOUNDARY, &ToScriptHost::Step(Box::new(step.clone())), read))? {
            ToScriptHost::Step(read) => Ok(*read),
            other => Err(Broken(format!("{BOUNDARY}: a step was read as {}", kind(&other)))),
        }
    }

    /// A context's close, as the decoder's end of the link writes it:
    /// whether a batch now answers it. Nothing is written for a context
    /// the link does not hold open, nor once the scripts have stopped.
    ///
    /// # Errors
    /// When the link refuses it, or a reader refuses it.
    pub fn close(&mut self, context: ContextId) -> Result<bool, Broken> {
        const BOUNDARY: &str = "the decoder to the script host";
        if self.link_stopped() || !self.host.is_open(context) {
            return Ok(false);
        }
        let mut bytes = Vec::new();
        self.host.close(&mut bytes, context).map_err(|refusal| Broken(format!("{BOUNDARY}: the decoder's end of the link refuses the close: {refusal}")))?;
        match link_messages(&bytes)?.as_slice() {
            [ToScriptHost::ContextClose(read)] if *read == context => {
                self.messages = self.messages.saturating_add(1);
                Ok(true)
            }
            other => Err(Broken(format!("{BOUNDARY}: a close was written as {other:?}"))),
        }
    }

    /// A message the script host writes to its decoder, as the trusted
    /// core relays it and the decoder reads it.
    fn host_said(&mut self, message: &FromScriptHost) -> Result<FromScriptHost, Broken> {
        const BOUNDARY: &str = "the script host to the decoder";
        let mut bytes = Vec::new();
        protocol::script::write_to_decoder(&mut bytes, message)
            .map_err(|error| Broken(format!("{BOUNDARY}: the script host refuses its own {}: {error}", kind(message))))?;
        let mut input = bytes.as_slice();
        let relayed = match read_host_output(&mut input) {
            Ok(Some(HostOutput::ToDecoder(relayed))) if input.is_empty() => relayed,
            Ok(other) => return Err(Broken(format!("{BOUNDARY}: the trusted core's relay read {} as {other:?}", kind(message)))),
            Err(error) => return Err(Broken(format!("{BOUNDARY}: the trusted core's relay refused {}: {error}", kind(message)))),
        };
        let mut frame = relayed.frame();
        let read = match read_decoder_input(&mut frame) {
            Ok(Some(DecoderInput::Link(read))) => Ok(Some(read)),
            Ok(Some(DecoderInput::Core(core))) => Err(format!("it was read as the trusted core's {}", kind(&core))),
            Ok(None) => Ok(None),
            Err(error) => Err(error.to_string()),
        };
        let read = whole(BOUNDARY, &kind(message), read, frame.len())?;
        self.counted(same(BOUNDARY, message, read))
    }

    /// A batch the script host answers with, as the decoder reads it and
    /// its end of the link takes it: it must answer `asked`.
    ///
    /// # Errors
    /// When a reader refuses it, or the link takes it for anything but the
    /// answer to `asked`.
    pub fn batch(&mut self, batch: Batch, asked: Asked) -> Result<Batch, Broken> {
        let read = self.host_said(&FromScriptHost::Batch(Box::new(batch)))?;
        match self.host.receive(read) {
            Received::Batch { asked: answered, batch } if answered == asked => Ok(*batch),
            other => Err(Broken(format!("the script host to the decoder: the batch answering {asked:?} was taken as {other:?}"))),
        }
    }

    /// The script host's FAILED for each context it held, as it says them
    /// when its container stops for good, and the decoder's end of the
    /// link takes them.
    ///
    /// # Errors
    /// When a reader refuses one.
    pub fn failed(&mut self, contexts: &[ContextId], reason: FailReason, text: &str) -> Result<(), Broken> {
        let text: String = text.chars().filter(|character| !character.is_control()).take(protocol::script::MAX_LOG_CHARS).collect();
        for &context in contexts {
            let read = self.host_said(&FromScriptHost::Failed { context, reason, text: text.clone() })?;
            let _taken = self.host.receive(read);
        }
        Ok(())
    }

    /// A request the script host writes for the web client: read as the
    /// trusted core reads the script host's output, relayed in the client
    /// form with the partition's token, and read as the web client reads
    /// it.
    ///
    /// # Errors
    /// When a writer, the relay or a reader refuses it, or it reads back
    /// as another.
    pub fn request(&mut self, message: &ToWebClient) -> Result<(), Broken> {
        const BOUNDARY: &str = "the script host to the web client";
        let mut bytes = Vec::new();
        write_request(&mut bytes, message).map_err(|error| Broken(format!("{BOUNDARY}: the script host refuses its own {}: {error}", kind(message))))?;
        let mut input = bytes.as_slice();
        let relayed = match read_host_output(&mut input) {
            Ok(Some(HostOutput::Request(relayed))) if input.is_empty() => relayed,
            Ok(other) => return Err(Broken(format!("{BOUNDARY}: the trusted core's relay read {} as {other:?}", kind(message)))),
            Err(error) => return Err(Broken(format!("{BOUNDARY}: the trusted core's relay refused {}: {error}", kind(message)))),
        };
        let token = PartitionToken::new(TOKEN);
        let (mut written, mut client) = (relayed.into_frame(), Vec::new());
        relay_to_client(TAB, &token, &mut written, &mut client)
            .map_err(|error| Broken(format!("{BOUNDARY}: the trusted core's relay refused {}: {error}", kind(message))))?;
        let mut input = client.as_slice();
        let read = read_to_client(&mut input, &token).map_err(|error| error.to_string());
        let (tab, read) = whole(BOUNDARY, &kind(message), read, input.len())?;
        if tab != TAB || !written.is_empty() {
            return Err(Broken(format!("{BOUNDARY}: {} was relayed for another tab, or in part", kind(message))));
        }
        self.counted(same(BOUNDARY, message, read).map(|_| ()))
    }

    /// An answer the web client writes for the script host: read as the
    /// trusted core's relay reads the web client, and as the script host
    /// reads its input.
    ///
    /// # Errors
    /// When a writer, the relay or a reader refuses it, or it reads back
    /// as another.
    pub fn answer(&mut self, message: &FromWebClient) -> Result<(), Broken> {
        const BOUNDARY: &str = "the web client to the script host";
        let mut bytes = Vec::new();
        write_from_client(&mut bytes, TAB, message)
            .map_err(|error| Broken(format!("{BOUNDARY}: the web client refuses its own {}: {error}", kind(message))))?;
        let mut input = bytes.as_slice();
        let frame = match relay_from_client(&mut input) {
            Ok(Some(FromClientFrame::Answer { tab: TAB, frame })) if input.is_empty() => frame,
            Ok(other) => return Err(Broken(format!("{BOUNDARY}: the trusted core's relay read {} as {other:?}", kind(message)))),
            Err(error) => return Err(Broken(format!("{BOUNDARY}: the trusted core's relay refused {}: {error}", kind(message)))),
        };
        let mut input = frame.as_slice();
        let read = match read_host_input(&mut input) {
            Ok(Some(HostInput::Answer(read))) => Ok(Some(read)),
            Ok(Some(HostInput::Link(link))) => Err(format!("it was read as the script link's {}", kind(&link))),
            Ok(None) => Ok(None),
            Err(error) => Err(error.to_string()),
        };
        let read = whole(BOUNDARY, &kind(message), read, input.len())?;
        self.counted(same(BOUNDARY, message, read).map(|_| ()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kind named in a broken run's message is the variant's name.
    #[test]
    fn a_kind_is_its_variant() {
        assert_eq!(kind(&ToDecoder::End), "End");
        assert_eq!(kind(&ToDecoder::Opened(Some(0x100))), "Opened");
    }
}
