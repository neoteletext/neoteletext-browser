//! Local access: whether anything may reach this computer or the local
//! network, and which addresses there (the browser's DEC-7466, the
//! owner's of 23 November 2026). Without the flag [`FLAG`] nothing may:
//! every request whose connected address is in the loopback or local
//! address space is refused, from a page, a script, an event stream, a
//! WebSocket, a page file opened from disk or the browser's own fetch of
//! a channel's files. With it, only what its list names may, and then
//! under the rules of neoteletext-common's DEC-7315 (a gate, not an
//! override: DEC-7466 version 4).
//!
//! The list is read once, by the trusted core, from the browser's command
//! line; the core gives it to each fetcher and web client it starts as
//! one argument written by [`LocalAccess::argument`], which they read
//! back with the same [`LocalAccess::parse`]. Nothing a page sends
//! carries it.
//!
//! The list's reading, the address spaces and the decision are the one
//! rule's, the engine's crate `neoteletext-local-access` (DEC-7470, the
//! engine's REQ-7487); this module adds what the browser alone needs: the
//! argument a process is started with, and the records of local access
//! its processes send.

use std::net::IpAddr;

use neoteletext_local_access::AllowList;
pub use neoteletext_local_access::Item;
pub use neoteletext_local_access::list::{ALL, FLAG, LOCALHOST, MAX_ITEM_TEXT, MAX_ITEMS};

use crate::coded::coded;
use crate::web::{AddressSpace, Reason};
use crate::{Fields, ProtocolError, push_text};

/// The address space of `ip` by the one rule (the engine's
/// `neoteletext_local_access::space_of`, REQ-7479), as the browser's
/// messages name it.
#[must_use]
pub fn space_of(ip: IpAddr) -> AddressSpace {
    match neoteletext_local_access::space_of(ip) {
        neoteletext_local_access::AddressSpace::Public => AddressSpace::Public,
        neoteletext_local_access::AddressSpace::Local => AddressSpace::Local,
        neoteletext_local_access::AddressSpace::Loopback => AddressSpace::Loopback,
    }
}

pub use neoteletext_local_access::list::Summary;
pub use neoteletext_local_access::{Access, Asker, HostCheck, NameRefusal};

/// The one rule's word for a page of the space `space`, secure or not.
#[must_use]
pub const fn asker(space: AddressSpace, secure: bool) -> Asker {
    let space = match space {
        AddressSpace::Public => neoteletext_local_access::AddressSpace::Public,
        AddressSpace::Local => neoteletext_local_access::AddressSpace::Local,
        AddressSpace::Loopback => neoteletext_local_access::AddressSpace::Loopback,
    };
    Asker { space, secure }
}

/// What `host` is before any lookup, by the one rule
/// (`neoteletext_local_access::judge_host`, REQ-7478), under the local
/// access `flag`: the one place the fetcher's two paths and the broker ask
/// it.
#[must_use]
pub fn judge_host(host: &str, flag: Option<&LocalAccess>) -> HostCheck {
    neoteletext_local_access::judge_host(host, flag.map(LocalAccess::list))
}

/// The one decision (the engine's `neoteletext_local_access::decide`,
/// REQ-7475): whether `target` may be reached, by the page `asker` or,
/// with none, by the browser's own fetch of a channel's files, when the
/// browser was started with the local access `flag`. A request to the
/// page's own origin is judged as any other, stricter than the behaviour
/// followed, so that a name pointed at the local network after its page
/// was loaded is not that page's to ask.
#[must_use]
pub fn decide(flag: Option<&LocalAccess>, asker: Option<Asker>, target: IpAddr) -> Access {
    neoteletext_local_access::decide(flag.map(LocalAccess::list), asker, target)
}

/// The local access the browser was started with: present only when
/// [`FLAG`] was given, and never empty. The list and its reading are the
/// one rule's ([`AllowList`]); this adds what the browser alone needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalAccess {
    list: AllowList,
}

impl LocalAccess {
    /// Reads every use of the flag on a command line, each `value` the
    /// text after `=` (the one rule's `AllowList::parse`).
    ///
    /// # Errors
    /// The message to print, naming the item and the forms allowed
    /// (REQ-7473): the browser does not start.
    pub fn parse<'a>(values: impl IntoIterator<Item = &'a str>) -> Result<Self, String> {
        AllowList::parse(values).map(|list| Self { list }).map_err(|error| error.to_string())
    }

    /// The list, as the one rule decides by it.
    #[must_use]
    pub const fn list(&self) -> &AllowList {
        &self.list
    }

    /// The items, as read.
    #[must_use]
    pub fn items(&self) -> &[Item] {
        self.list.items()
    }

    /// Whether the list allows `ip`.
    #[must_use]
    pub fn allows(&self, ip: IpAddr) -> bool {
        self.list.allows(ip)
    }

    /// The one argument a fetcher or web client is started with, which
    /// [`LocalAccess::parse`] reads back as this list.
    #[must_use]
    pub fn argument(&self) -> String {
        self.list.to_string()
    }

    /// How many of each kind the list allows, for the strip's words.
    #[must_use]
    pub fn summary(&self) -> Summary {
        self.list.summary()
    }
}

coded! {
    /// What asked for an address on this computer or the local network,
    /// for the log (DEC-7466 item 4).
    LocalKind, "local access kind" {
        /// The browser's own fetch of a channel's or a page's files.
        PageLoad = 0,
        /// A script's `fetch`.
        Fetch = 1,
        /// A script's `EventSource`.
        EventStream = 2,
        /// A script's `WebSocket`.
        WebSocket = 3,
    }
}

coded! {
    /// What a local access request was given, for the log (DEC-7466
    /// item 4): allowed, or the reason it was refused.
    LocalOutcome, "local access outcome" {
        /// It was made.
        Allowed = 0,
        /// The browser was not started with [`FLAG`].
        NoFlag = 1,
        /// The flag's list does not name the address.
        NotListed = 2,
        /// It needs the viewer's permission, which the browser cannot yet
        /// ask for: refused.
        NeedsPermission = 3,
        /// Refused without asking: a page from the internet that is not
        /// a secure context, or a local name through a proxy.
        Refused = 4,
        /// A local name, or one that is no name or reads as a number,
        /// refused before any lookup (REQ-7478).
        LocalName = 5,
    }
}

impl LocalOutcome {
    /// The outcome a request that failed with `reason` was given, if the
    /// reason is one of local access's.
    #[must_use]
    pub const fn of_failure(reason: Reason) -> Option<Self> {
        match reason {
            Reason::LocalOff => Some(Self::NoFlag),
            Reason::LocalNotListed => Some(Self::NotListed),
            Reason::LocalPermission | Reason::DevicePermission => Some(Self::NeedsPermission),
            Reason::LocalRefused => Some(Self::Refused),
            Reason::LocalName => Some(Self::LocalName),
            _ => None,
        }
    }

    /// How the log says it.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::NoFlag => "refused: the browser was not started with --allow-local-ips",
            Self::NotListed => "refused: not among the addresses --allow-local-ips allows",
            Self::NeedsPermission => "refused: needs the viewer's permission, which the browser cannot yet ask for",
            Self::Refused => "refused",
            Self::LocalName => "refused: a local name, before any lookup",
        }
    }
}

impl LocalKind {
    /// How the log says it.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::PageLoad => "page load",
            Self::Fetch => "fetch",
            Self::EventStream => "event stream",
            Self::WebSocket => "WebSocket",
        }
    }
}

/// The longest target a record names: a host name refused by name
/// through a proxy, at most 253 characters (RFC 1035 section 2.3.4, as
/// written without its last dot), or an address.
pub const MAX_TARGET_BYTES: usize = 253;

/// One local access request, as a fetcher or a web client tells the
/// trusted core of it, which writes it to the channel's Log tab and the
/// browser's own log (DEC-7466 item 4). Nothing of the request's body or
/// headers is in it. The tab is the message's own; the time is the
/// trusted core's when it reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalAccessRecord {
    /// The address as connected, or as resolved when it was refused
    /// before connecting; a host name when it was refused by its name
    /// alone, through a proxy or by the engine's own check.
    pub target: String,
    /// The port, 0 when it was not known.
    pub port: u16,
    /// What asked.
    pub kind: LocalKind,
    /// What it was given.
    pub outcome: LocalOutcome,
    /// How many records the process did not send before this one, its
    /// own bound on them having been reached.
    pub unwritten: u32,
}

impl LocalAccessRecord {
    /// Writes the record's fields.
    ///
    /// # Errors
    /// When the target is longer than [`MAX_TARGET_BYTES`].
    pub(crate) fn write(&self, payload: &mut Vec<u8>) -> Result<(), ProtocolError> {
        payload.extend_from_slice(&[self.kind.code(), self.outcome.code()]);
        payload.extend_from_slice(&self.port.to_be_bytes());
        payload.extend_from_slice(&self.unwritten.to_be_bytes());
        push_text(payload, &self.target, MAX_TARGET_BYTES)
    }

    /// Reads the record's fields.
    ///
    /// # Errors
    /// When a field is malformed or out of its bounds.
    pub(crate) fn read(fields: &mut Fields<'_>) -> Result<Self, ProtocolError> {
        let kind = LocalKind::of(fields.u8()?)?;
        let outcome = LocalOutcome::of(fields.u8()?)?;
        let (port, unwritten) = (fields.u16()?, fields.u32()?);
        let target = fields.text(MAX_TARGET_BYTES)?;
        Ok(Self { target, port, kind, outcome, unwritten })
    }
}

#[cfg(test)]
mod tests;
