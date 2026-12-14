//! The broker's wire format: each message a kind byte, a big-endian
//! length and a payload, every field read within its bound. The broker's
//! one input from another process, and fuzzed (`broker_requests`,
//! `broker_replies`).

use std::fmt;
use std::io;
use std::net::SocketAddr;

use super::{
    ChooseKind, HEADER_BYTES, KIND_CHOOSE, KIND_DONE, KIND_EXITED, KIND_FAILED, KIND_HEALTHY, KIND_INSTRUMENTS, KIND_KEY, KIND_KILL, KIND_LINKED,
    KIND_LOCAL_TIME, KIND_LOOK_UP_PROXY, KIND_OPEN_WEB, KIND_OPENINGS, KIND_PIPE, KIND_PROCESSOR_TIME, KIND_PROXY_AT, KIND_RAISE_THREAD, KIND_READ,
    KIND_READ_FONT, KIND_READ_PICTURE, KIND_READ_SCRIPT, KIND_SAVE, KIND_SOURCE, KIND_SPAWN, KIND_SPAWNED, KIND_SPENT, KIND_TIME, KIND_UPDATE_STATE,
    KIND_VIEWER_KEYS_KEY, KIND_WAIT, MAX_ARGUMENTS, MAX_REPLY, MAX_SAVE, MAX_TEXT, Program, SEALING_KEY_BYTES,
};
use crate::LocalTime;

/// How a helper ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exit {
    /// It ended successfully.
    pub success: bool,
    /// How, in the system's words, or its parent's when its parent ended
    /// it for its memory.
    pub text: String,
    /// Its parent ended it for holding more memory than its bound
    /// (DEC-7828): on macOS, where the broker holds the bound from
    /// outside.
    pub past_memory_bound: bool,
}

impl Exit {
    /// How a helper ended, from its status and whether its parent ended
    /// it for its memory.
    #[must_use]
    pub fn of(status: std::process::ExitStatus, stop: Option<crate::MemoryStop>) -> Self {
        /// Bytes in a mebibyte, for what is reported.
        const MEBIBYTE: u64 = 1024 * 1024;
        match stop {
            Some(stop) => Self {
                success: false,
                text: format!(
                    "ended by its parent for holding {} MiB, past its memory bound of {} MiB ({status})",
                    stop.held.div_ceil(MEBIBYTE),
                    stop.bound / MEBIBYTE
                ),
                past_memory_bound: true,
            },
            None => Self::from(status),
        }
    }
}

impl fmt::Display for Exit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl From<std::process::ExitStatus> for Exit {
    fn from(status: std::process::ExitStatus) -> Self {
        Self { success: status.success(), text: status.to_string(), past_memory_bound: false }
    }
}

/// A request from the core.
#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    /// Start a helper.
    Spawn {
        /// Which.
        program: Program,
        /// May a network helper reach the local network.
        local_network: bool,
        /// The one UDP port a fetcher may reach, its channel's own
        /// (REQ-6981); no other program is given one.
        udp_port: Option<u16>,
        /// Its arguments.
        arguments: Vec<String>,
    },
    /// End a helper.
    Kill(u32),
    /// Wait for a helper to end.
    Wait(u32),
    /// Read a file channel.
    Read(String),
    /// Hand a web address to the system's browser.
    OpenWeb(String),
    /// The time, and the local time zone's offset from it, which the core
    /// cannot read from the system's files (`history-and-bookmarks.md`
    /// section 7).
    LocalTime,
    /// The viewer key file's sealing key, from the platform's secret
    /// store, which the core cannot reach (VS-108).
    ViewerKeysKey,
    /// The version is healthy (`installation-and-updates.md` section 3.2):
    /// the broker tells the launcher, which commits a trial.
    Healthy,
    /// The launcher's state file, which the core may not read itself:
    /// answered with its bytes, or refused when no launcher started the
    /// broker.
    UpdateState,
    /// Show the file dialog (DEC-1551 item 1). Answered at once: the choice
    /// comes later on the pipe of [`Request::Openings`], because a dialog may
    /// stay open for minutes and this channel answers one request at a time.
    Choose {
        /// What it chooses.
        kind: ChooseKind,
        /// The window to place it over, as the chooser reads it, or nothing.
        parent: String,
        /// The choice is kept: not one made in a private window.
        keep: bool,
    },
    /// The pipe on which what opens from outside arrives: a choice, and what
    /// a second start hands over. Answered with it once.
    Openings,
    /// Read a picture the user chose in the picture dialog, to convert
    /// (`docs/picture-tools.md`): answered with its bytes, which the core
    /// passes to a decoder unread.
    ReadPicture(String),
    /// Read a font for pictures the user chose in the font dialog
    /// (renderer parity PAR-35): answered with its bytes, at most its
    /// language's bound, which the core passes to the decoders unread.
    ReadFont(String),
    /// Read the script a page file opened from disk names (the script
    /// API's specification section 12.7; DEC-7315): the file of that name
    /// in the page file's own folder and nowhere else, under the page
    /// file's grant. Answered with its bytes, at most a script's bound,
    /// which the core passes to the decoder unread.
    ReadScript {
        /// The page file, as it was opened.
        file: String,
        /// The script's name, as the page file gave it: never a path.
        name: String,
    },
    /// The processor time a helper has used, as the operating system
    /// accounts it (REQ-6626 item 1 a): the core may not read another
    /// process's account from its sandbox, and never takes a helper's own
    /// word for it.
    ProcessorTime(u32),
    /// Write the converted page where the user last chose to save it, of
    /// this kind, once: the core never names the path.
    Save {
        /// The save dialog's kind, which must be the last one chosen.
        kind: ChooseKind,
        /// The page, at most [`MAX_SAVE`] bytes.
        bytes: Vec<u8>,
    },
    /// Resolve the proxy the viewer configured, by its host and port, as
    /// the broker resolves it for every proxy connection it makes (DEC-637
    /// version 4 item 3): the core, which has no network (DEC-7469), shows
    /// that address beside the proxy and starts its helpers with it.
    LookUpProxy {
        /// The proxy's host: a name, or an address written out.
        host: String,
        /// Its port, never 0.
        port: u16,
    },
    /// Start an instrument process for the sound helper the core knows by
    /// this number (DEC-7605, DEC-7773 item 2): one for each channel
    /// identity whose views play local sounds. Its pipes go to the sound
    /// helper alone, over the sound helper's own channel; the core is
    /// answered with [`Reply::Linked`], its number, by which the core
    /// routes views to it and ends it.
    Instruments(u32),
    /// Give real-time precedence to the thread the sound helper the core
    /// knows by number `helper` named as `thread`, its number in the
    /// helper's own process namespace (DEC-8106): the sound output's
    /// thread. The broker gives it only to a thread of that very helper,
    /// and to one thread of it at a time; answered with done or failed.
    RaiseThread {
        /// The sound helper's number.
        helper: u32,
        /// The thread's number in the helper's process namespace.
        thread: u32,
    },
}

/// The broker's answer.
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    /// Started: its number and how it was confined; its pipes travel with
    /// the reply.
    Spawned {
        /// The number the core names it by.
        id: u32,
        /// How it was confined.
        report: String,
    },
    /// Done.
    Done,
    /// It ended.
    Exited(Exit),
    /// A file channel's bytes.
    Source(Vec<u8>),
    /// Refused, and why.
    Failed(String),
    /// The time and the local offset.
    Time(LocalTime),
    /// A helper's processor time since it started, in microseconds.
    Spent(u64),
    /// The viewer key file's sealing key.
    Key(Vec<u8>),
    /// The pipe of [`Request::Openings`], which travels with the reply.
    Pipe,
    /// The address the proxy of [`Request::LookUpProxy`] resolved to: the
    /// first the broker connects as that proxy.
    ProxyAt(SocketAddr),
    /// The instrument process of [`Request::Instruments`] started, and its
    /// pipes were handed to the sound helper with this number: no pipe
    /// travels with this reply.
    Linked {
        /// The number the core and the sound helper name it by.
        id: u32,
        /// How it was confined.
        report: String,
    },
}

pub(super) fn push_text(payload: &mut Vec<u8>, text: &str) -> io::Result<()> {
    let length = u16::try_from(text.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    if text.len() > MAX_TEXT {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "text too long"));
    }
    payload.extend_from_slice(&length.to_be_bytes());
    payload.extend_from_slice(text.as_bytes());
    Ok(())
}

/// Reads fields, refusing anything short, long or not UTF-8.
pub(super) struct Fields<'a>(pub(super) &'a [u8]);

impl<'a> Fields<'a> {
    pub(super) fn take(&mut self, count: usize) -> io::Result<&'a [u8]> {
        if self.0.len() < count {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "message ends early"));
        }
        let (taken, rest) = self.0.split_at(count);
        self.0 = rest;
        Ok(taken)
    }

    pub(super) fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?.first().copied().unwrap_or(0))
    }

    pub(super) fn flag(&mut self) -> io::Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(io::Error::new(io::ErrorKind::InvalidData, "a flag that is not one")),
        }
    }

    pub(super) fn u16(&mut self) -> io::Result<u16> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().map_err(|_| io::ErrorKind::InvalidData)?))
    }

    pub(super) fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().map_err(|_| io::ErrorKind::InvalidData)?))
    }

    pub(super) fn text(&mut self) -> io::Result<String> {
        let length = usize::from(self.u16()?);
        if length > MAX_TEXT {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "text too long"));
        }
        String::from_utf8(self.take(length)?.to_vec()).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "text not UTF-8"))
    }

    pub(super) fn end(&self) -> io::Result<()> {
        if self.0.is_empty() { Ok(()) } else { Err(io::Error::new(io::ErrorKind::InvalidData, "message longer than its fields")) }
    }
}

pub(crate) fn frame(kind: u8, payload: &[u8]) -> io::Result<Vec<u8>> {
    let length = u32::try_from(payload.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut bytes = Vec::with_capacity(HEADER_BYTES.saturating_add(payload.len()));
    bytes.push(kind);
    bytes.extend_from_slice(&length.to_be_bytes());
    bytes.extend_from_slice(payload);
    Ok(bytes)
}

/// How a spawn request says no UDP port is allowed: port 0, which is no
/// channel's (RFC 6335 section 6 reserves it).
const NO_UDP_PORT: u16 = 0;

/// Whether `program` may be given the UDP port `udp_port`: a fetcher may
/// be given one, for its channel's shared connection (REQ-6981); no other
/// program may, the phone keyboard, which shares the fetcher's role,
/// among them; and port 0 names none.
pub(crate) fn udp_allowed(program: Program, udp_port: Option<u16>) -> bool {
    match udp_port {
        None => true,
        Some(port) => program == Program::Fetcher && port != NO_UDP_PORT,
    }
}

/// A request as bytes.
///
/// # Errors
/// When it breaks a bound.
pub fn encode_request(request: &Request) -> io::Result<Vec<u8>> {
    let mut payload = Vec::new();
    let kind = match request {
        Request::Spawn { program, local_network, udp_port, arguments } => {
            if arguments.len() > MAX_ARGUMENTS {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "too many arguments"));
            }
            if !udp_allowed(*program, *udp_port) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "a UDP port is a fetcher's alone, and never port 0"));
            }
            payload.push(program.code());
            payload.push(u8::from(*local_network));
            payload.extend_from_slice(&udp_port.unwrap_or(NO_UDP_PORT).to_be_bytes());
            payload.extend_from_slice(&u16::try_from(arguments.len()).map_err(|_| io::ErrorKind::InvalidInput)?.to_be_bytes());
            for argument in arguments {
                push_text(&mut payload, argument)?;
            }
            KIND_SPAWN
        }
        Request::Kill(id) => {
            payload.extend_from_slice(&id.to_be_bytes());
            KIND_KILL
        }
        Request::Wait(id) => {
            payload.extend_from_slice(&id.to_be_bytes());
            KIND_WAIT
        }
        Request::ProcessorTime(id) => {
            payload.extend_from_slice(&id.to_be_bytes());
            KIND_PROCESSOR_TIME
        }
        Request::Instruments(sound) => {
            payload.extend_from_slice(&sound.to_be_bytes());
            KIND_INSTRUMENTS
        }
        Request::RaiseThread { helper, thread } => {
            payload.extend_from_slice(&helper.to_be_bytes());
            payload.extend_from_slice(&thread.to_be_bytes());
            KIND_RAISE_THREAD
        }
        Request::Read(path) => {
            push_text(&mut payload, path)?;
            KIND_READ
        }
        Request::OpenWeb(address) => {
            push_text(&mut payload, address)?;
            KIND_OPEN_WEB
        }
        Request::LocalTime => KIND_LOCAL_TIME,
        Request::ViewerKeysKey => KIND_VIEWER_KEYS_KEY,
        Request::Healthy => KIND_HEALTHY,
        Request::UpdateState => KIND_UPDATE_STATE,
        Request::Choose { kind, parent, keep } => {
            payload.push(kind.code());
            payload.push(u8::from(*keep));
            push_text(&mut payload, parent)?;
            KIND_CHOOSE
        }
        Request::Openings => KIND_OPENINGS,
        Request::ReadPicture(path) => {
            push_text(&mut payload, path)?;
            KIND_READ_PICTURE
        }
        Request::ReadFont(path) => {
            push_text(&mut payload, path)?;
            KIND_READ_FONT
        }
        Request::ReadScript { file, name } => {
            push_text(&mut payload, file)?;
            push_text(&mut payload, name)?;
            KIND_READ_SCRIPT
        }
        Request::Save { kind, bytes } => {
            if !kind.is_save() || bytes.len() > MAX_SAVE {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a save, or too large"));
            }
            payload.push(kind.code());
            payload.extend_from_slice(bytes);
            KIND_SAVE
        }
        Request::LookUpProxy { host, port } => {
            if !super::connect::is_host(host) || *port == 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a host and port a proxy may have"));
            }
            payload.extend_from_slice(&port.to_be_bytes());
            push_text(&mut payload, host)?;
            KIND_LOOK_UP_PROXY
        }
    };
    frame(kind, &payload)
}

/// A request read from its kind and payload, strictly: the broker's one
/// input from another process.
///
/// # Errors
/// On any malformed or out-of-bounds request.
pub fn decode_request(kind: u8, payload: &[u8]) -> io::Result<Request> {
    let mut fields = Fields(payload);
    let request = match kind {
        KIND_SPAWN => {
            let program = Program::from_code(fields.u8()?).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no such program"))?;
            let local_network = fields.flag()?;
            let udp_port = Some(fields.u16()?).filter(|&port| port != NO_UDP_PORT);
            if !udp_allowed(program, udp_port) {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "a UDP port is a fetcher's alone"));
            }
            let count = usize::from(fields.u16()?);
            if count > MAX_ARGUMENTS {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "too many arguments"));
            }
            let arguments = (0..count).map(|_| fields.text()).collect::<io::Result<Vec<_>>>()?;
            Request::Spawn { program, local_network, udp_port, arguments }
        }
        KIND_KILL => Request::Kill(fields.u32()?),
        KIND_WAIT => Request::Wait(fields.u32()?),
        KIND_PROCESSOR_TIME => Request::ProcessorTime(fields.u32()?),
        KIND_INSTRUMENTS => Request::Instruments(fields.u32()?),
        KIND_RAISE_THREAD => Request::RaiseThread { helper: fields.u32()?, thread: fields.u32()? },
        KIND_READ => Request::Read(fields.text()?),
        KIND_OPEN_WEB => Request::OpenWeb(fields.text()?),
        KIND_LOCAL_TIME => Request::LocalTime,
        KIND_VIEWER_KEYS_KEY => Request::ViewerKeysKey,
        KIND_HEALTHY => Request::Healthy,
        KIND_UPDATE_STATE => Request::UpdateState,
        KIND_CHOOSE => {
            let kind = ChooseKind::from_code(fields.u8()?).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no such kind of choice"))?;
            let keep = fields.flag()?;
            Request::Choose { kind, keep, parent: fields.text()? }
        }
        KIND_OPENINGS => Request::Openings,
        KIND_READ_PICTURE => Request::ReadPicture(fields.text()?),
        KIND_READ_FONT => Request::ReadFont(fields.text()?),
        KIND_READ_SCRIPT => Request::ReadScript { file: fields.text()?, name: fields.text()? },
        KIND_SAVE => {
            let kind = ChooseKind::from_code(fields.u8()?).filter(|kind| kind.is_save());
            let kind = kind.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not a kind of save"))?;
            if fields.0.len() > MAX_SAVE {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "too much to save"));
            }
            let bytes = core::mem::take(&mut fields.0).to_vec();
            Request::Save { kind, bytes }
        }
        KIND_LOOK_UP_PROXY => {
            let port = fields.u16()?;
            let host = fields.text()?;
            // The same bound a network helper's request is held to: nothing
            // a resolver or a log could read as more than one name.
            if !super::connect::is_host(&host) || port == 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "not a host and port a proxy may have"));
            }
            Request::LookUpProxy { host, port }
        }
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "no such request")),
    };
    fields.end()?;
    Ok(request)
}

/// A reply as bytes.
///
/// # Errors
/// When it breaks a bound.
pub fn encode_reply(reply: &Reply) -> io::Result<Vec<u8>> {
    let mut payload = Vec::new();
    let kind = match reply {
        Reply::Spawned { id, report } => {
            payload.extend_from_slice(&id.to_be_bytes());
            push_text(&mut payload, report)?;
            KIND_SPAWNED
        }
        Reply::Linked { id, report } => {
            payload.extend_from_slice(&id.to_be_bytes());
            push_text(&mut payload, report)?;
            KIND_LINKED
        }
        Reply::Done => KIND_DONE,
        Reply::Exited(exit) => {
            payload.push(u8::from(exit.success));
            payload.push(u8::from(exit.past_memory_bound));
            push_text(&mut payload, &exit.text)?;
            KIND_EXITED
        }
        Reply::Source(bytes) => {
            if bytes.len() > MAX_REPLY {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "source too large"));
            }
            payload.extend_from_slice(bytes);
            KIND_SOURCE
        }
        Reply::Failed(reason) => {
            push_text(&mut payload, reason)?;
            KIND_FAILED
        }
        Reply::Time(time) => {
            if !time.is_plausible() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "an offset no zone has"));
            }
            payload.extend_from_slice(&time.utc.to_be_bytes());
            payload.extend_from_slice(&time.offset.to_be_bytes());
            KIND_TIME
        }
        Reply::Key(key) => {
            if key.len() != SEALING_KEY_BYTES {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "a key of the wrong length"));
            }
            payload.extend_from_slice(key);
            KIND_KEY
        }
        Reply::Pipe => KIND_PIPE,
        Reply::Spent(microseconds) => {
            payload.extend_from_slice(&microseconds.to_be_bytes());
            KIND_SPENT
        }
        Reply::ProxyAt(address) => {
            super::connect::push_address(&mut payload, *address);
            KIND_PROXY_AT
        }
    };
    frame(kind, &payload)
}

/// A reply read from its kind and payload, strictly.
///
/// # Errors
/// On any malformed reply.
pub fn decode_reply(kind: u8, payload: Vec<u8>) -> io::Result<Reply> {
    if kind == KIND_SOURCE {
        return Ok(Reply::Source(payload));
    }
    let mut fields = Fields(&payload);
    let reply = match kind {
        KIND_SPAWNED => Reply::Spawned { id: fields.u32()?, report: fields.text()? },
        KIND_DONE => Reply::Done,
        KIND_EXITED => {
            let success = fields.u8()? == 1;
            let past_memory_bound = fields.u8()? == 1;
            Reply::Exited(Exit { success, text: fields.text()?, past_memory_bound })
        }
        KIND_FAILED => Reply::Failed(fields.text()?),
        KIND_TIME => {
            let utc = i64::from_be_bytes(fields.take(8)?.try_into().map_err(|_| io::ErrorKind::InvalidData)?);
            let offset = i32::from_be_bytes(fields.take(4)?.try_into().map_err(|_| io::ErrorKind::InvalidData)?);
            let time = LocalTime { utc, offset };
            if !time.is_plausible() {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "an offset no zone has"));
            }
            Reply::Time(time)
        }
        KIND_KEY => Reply::Key(fields.take(SEALING_KEY_BYTES)?.to_vec()),
        KIND_PIPE => Reply::Pipe,
        KIND_SPENT => Reply::Spent(u64::from_be_bytes(fields.take(8)?.try_into().map_err(|_| io::ErrorKind::InvalidData)?)),
        KIND_PROXY_AT => Reply::ProxyAt(super::connect::take_address(&mut fields)?),
        KIND_LINKED => Reply::Linked { id: fields.u32()?, report: fields.text()? },
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "no such reply")),
    };
    fields.end()?;
    Ok(reply)
}

/// A frame's header: its kind, and its length if within `max`.
pub(crate) fn header(bytes: [u8; HEADER_BYTES], max: usize) -> io::Result<(u8, usize)> {
    let [kind, a, b, c, d] = bytes;
    let length = u32::from_be_bytes([a, b, c, d]) as usize;
    if length > max {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "message too long"));
    }
    Ok((kind, length))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::arithmetic_side_effects, reason = "a test")]
mod tests {
    use super::*;
    use crate::broker::MAX_REQUEST;
    use crate::{MAX_OFFSET, Role};

    fn round_trip(request: &Request) -> Request {
        let bytes = encode_request(request).unwrap();
        let (kind, length) = header(bytes[..HEADER_BYTES].try_into().unwrap(), MAX_REQUEST).unwrap();
        assert_eq!(length, bytes.len() - HEADER_BYTES);
        decode_request(kind, &bytes[HEADER_BYTES..]).unwrap()
    }

    #[test]
    fn every_request_and_reply_round_trips() {
        for request in [
            Request::Spawn { program: Program::Fetcher, local_network: true, udp_port: None, arguments: vec!["http://a.example/".into(), "--proxy".into()] },
            Request::Spawn { program: Program::Fetcher, local_network: false, udp_port: Some(443), arguments: vec!["https://a.example/".into()] },
            Request::Kill(7),
            Request::Wait(9),
            Request::ProcessorTime(u32::MAX),
            Request::Instruments(4),
            Request::RaiseThread { helper: 3, thread: u32::MAX },
            Request::Read("/tmp/x.t42".into()),
            Request::OpenWeb("https://a.example/".into()),
            Request::LocalTime,
            Request::ViewerKeysKey,
            Request::Healthy,
            Request::UpdateState,
            Request::Spawn {
                program: Program::Updater,
                local_network: false,
                udp_port: None,
                arguments: vec!["--proxy".into(), "http://proxy.example:3128".into()],
            },
            Request::Choose { kind: ChooseKind::Folder, parent: "x11:4a".into(), keep: false },
            Request::Choose { kind: ChooseKind::SaveT42, parent: String::new(), keep: true },
            Request::ReadPicture("/home/a/photo.jpg".into()),
            Request::ReadFont("/home/a/mine.regisfont".into()),
            Request::ReadScript { file: "/home/a/101.tti".into(), name: "own.js".into() },
            Request::Save { kind: ChooseKind::SaveTti, bytes: b"PN,10000\n".to_vec() },
            // Renderer parity PAR-36 item 2: the picture in ReGIS and NAPLPS.
            Request::Choose { kind: ChooseKind::SaveRegis, parent: String::new(), keep: true },
            Request::Choose { kind: ChooseKind::SaveNaplps, parent: String::new(), keep: false },
            Request::Save { kind: ChooseKind::SaveNaplps, bytes: vec![0x20; MAX_SAVE] },
            Request::Openings,
            Request::LookUpProxy { host: "proxy.example".into(), port: 3128 },
            Request::LookUpProxy { host: "2001:db8::1".into(), port: 1080 },
        ] {
            assert_eq!(round_trip(&request), request);
        }
        for reply in [
            Reply::Spawned { id: 3, report: "sandbox-exec".into() },
            Reply::Done,
            Reply::Exited(Exit { success: false, text: "signal: 9".into(), past_memory_bound: false }),
            Reply::Exited(Exit { success: false, text: "ended by its parent for holding 129 MiB".into(), past_memory_bound: true }),
            Reply::Source(vec![1, 2, 3]),
            Reply::Failed("no".into()),
            Reply::Time(LocalTime { utc: 1_792_656_300, offset: 39_600 }),
            Reply::Key(vec![9; SEALING_KEY_BYTES]),
            Reply::Pipe,
            Reply::Spent(u64::MAX),
            Reply::Linked { id: 12, report: "landlock".into() },
            Reply::ProxyAt("203.0.113.9:3128".parse().unwrap()),
            Reply::ProxyAt("[2001:db8::1]:1080".parse().unwrap()),
        ] {
            let bytes = encode_reply(&reply).unwrap();
            let (kind, _) = header(bytes[..HEADER_BYTES].try_into().unwrap(), MAX_REPLY).unwrap();
            assert_eq!(decode_reply(kind, bytes[HEADER_BYTES..].to_vec()).unwrap(), reply);
        }
    }

    /// neoteletext-common's REQ-1661: a fetcher is started with a channel's
    /// address of 8,000 octets, a web link of that length is handed over,
    /// and a `neottx://` link wrapping one fits a request.
    #[test]
    fn a_request_holds_an_address_of_8000_octets() {
        let address = "a".repeat("neottx://".len() + 8_000);
        for request in [
            Request::Spawn { program: Program::Fetcher, local_network: false, udp_port: None, arguments: vec![address.clone()] },
            Request::OpenWeb(address.clone()),
        ] {
            assert_eq!(round_trip(&request), request);
        }
    }

    /// A compromised core names only the browser's own programs, and every
    /// bound is held.
    #[test]
    fn a_request_out_of_bounds_is_refused() {
        assert!(decode_request(KIND_SPAWN, &[99, 0, 0, 0]).is_err(), "no such program");
        assert!(decode_request(KIND_SPAWN, &[1, 2, 0, 0]).is_err(), "a flag that is not one");
        let too_many = u16::try_from(MAX_ARGUMENTS + 1).unwrap().to_be_bytes();
        assert!(decode_request(KIND_SPAWN, &[1, 0, 0, 0, too_many[0], too_many[1]]).is_err());
        // REQ-6981: a UDP port is a fetcher's alone. The decoder (1), the
        // phone keyboard (4), which shares the fetcher's role, and the
        // updater (6) are refused one, in the request's reader and its
        // writer; a fetcher (2) is given it; and port 0 is none.
        let [high, low] = 443_u16.to_be_bytes();
        for other in [1, 3, 4, 5, 6] {
            assert!(decode_request(KIND_SPAWN, &[other, 0, high, low, 0, 0]).is_err(), "program {other} with a UDP port");
            assert!(decode_request(KIND_SPAWN, &[other, 0, 0, 0, 0, 0]).is_ok(), "program {other} without one");
        }
        assert_eq!(
            decode_request(KIND_SPAWN, &[2, 0, high, low, 0, 0]).unwrap(),
            Request::Spawn { program: Program::Fetcher, local_network: false, udp_port: Some(443), arguments: Vec::new() }
        );
        for program in [Program::Decoder, Program::Interface, Program::Keyboard, Program::Sound, Program::Updater] {
            assert!(encode_request(&Request::Spawn { program, local_network: false, udp_port: Some(443), arguments: Vec::new() }).is_err(), "{program:?}");
        }
        assert!(encode_request(&Request::Spawn { program: Program::Fetcher, local_network: false, udp_port: Some(0), arguments: Vec::new() }).is_err());
        assert!(decode_request(KIND_KILL, &[0, 0, 0]).is_err(), "short");
        assert!(decode_request(KIND_KILL, &[0, 0, 0, 1, 0]).is_err(), "long");
        assert!(decode_request(KIND_READ, &[0, 2, 0xFF, 0xFE]).is_err(), "not UTF-8");
        assert!(decode_request(77, &[]).is_err());
        assert!(decode_request(KIND_LOCAL_TIME, &[0]).is_err(), "long");
        assert!(decode_request(KIND_CHOOSE, &[11, 0, 0, 0]).is_err(), "no such kind of choice");
        assert!(decode_request(KIND_CHOOSE, &[1, 2, 0, 0]).is_err(), "a flag that is not one");
        let mut beyond = 1_i64.to_be_bytes().to_vec();
        beyond.extend_from_slice(&(MAX_OFFSET + 1).to_be_bytes());
        assert!(decode_reply(KIND_TIME, beyond).is_err(), "an offset no zone has");
        assert!(encode_reply(&Reply::Time(LocalTime { utc: 0, offset: -MAX_OFFSET - 1 })).is_err());
        assert!(header([KIND_SPAWN, 0xFF, 0xFF, 0xFF, 0xFF], MAX_REQUEST).is_err(), "too long");
        // A proxy's lookup names one host, by the network helpers' bound.
        for (host, port) in [("a.example b.example", 3128), ("", 3128), ("proxy.example", 0)] {
            assert!(encode_request(&Request::LookUpProxy { host: host.into(), port }).is_err(), "{host:?} {port}");
            let mut payload = port.to_be_bytes().to_vec();
            push_text(&mut payload, host).unwrap();
            assert!(decode_request(KIND_LOOK_UP_PROXY, &payload).is_err(), "{host:?} {port}");
        }
        // The role comes from the program, never from the core.
        assert_eq!(Program::Keyboard.role(), Role::Network);
        assert_eq!(Program::Fetcher.role(), Role::Network);
        assert_eq!(Program::Sound.role(), Role::Sound);
        assert_eq!(Program::Updater.role(), Role::Updater);
    }
}
