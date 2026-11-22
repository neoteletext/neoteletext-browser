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
//! The address spaces are DEC-7315 item 5's, defined here once
//! ([`listed_space`]) for the classification of a connected address and
//! for the check that a range names nothing public.

use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::coded::coded;
use crate::web::{AddressSpace, Reason};
use crate::{Fields, ProtocolError, push_text};

/// The flag that turns local access on, written `--allow-local-ips=LIST`
/// with LIST comma-separated (DEC-7466 item 2).
pub const FLAG: &str = "--allow-local-ips";
/// The item that allows every loopback and local address.
pub const ALL: &str = "all";
/// The item that allows this computer alone: the loopback space.
pub const LOCALHOST: &str = "localhost";
/// The most items one browser takes, every use of the flag together: a
/// developer names a few servers, and the list is checked against every
/// connection, so it is bounded as any input is.
pub const MAX_ITEMS: usize = 64;
/// The longest item read: the longest IPv6 address written out (45
/// characters, an IPv4-mapped one in full) and a slash and three digits.
pub const MAX_ITEM_TEXT: usize = 49;
/// The most addresses the engine's own check of a page load can hold
/// (the engine's `ALLOWED_LOCAL`, its agent's `Config::allowed_local`):
/// until the engine is changed, a page is opened from a local address
/// only when it is one of these, whatever else the list allows a
/// script (DEC-7466 version 4, point 3).
pub const ENGINE_ADDRESSES: usize = 4;

/// The addresses of this computer the engine is given for `localhost`:
/// the two a server on this computer listens on.
const LOCALHOST_ADDRESSES: [IpAddr; 2] = [IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V6(Ipv6Addr::LOCALHOST)];

/// The bits of an IPv4 address and of an IPv6 address.
const V4_BITS: u8 = 32;
const V6_BITS: u8 = 128;

/// The address blocks that are not public, as DEC-7315 item 5 lists
/// them, each a network address, its prefix length and its space. The
/// first block that holds an address gives its space, so a narrower
/// block comes before the wider one around it.
const V4_BLOCKS: [(Ipv4Addr, u8, AddressSpace); 8] = [
    // 0.0.0.0/32 is this computer (DEC-7315 item 5), the rest of 0/8
    // "this network" (RFC 1122 section 3.2.1.3).
    (Ipv4Addr::UNSPECIFIED, 32, AddressSpace::Loopback),
    (Ipv4Addr::new(127, 0, 0, 0), 8, AddressSpace::Loopback),
    (Ipv4Addr::UNSPECIFIED, 8, AddressSpace::Local),
    // Private addresses (RFC 1918).
    (Ipv4Addr::new(10, 0, 0, 0), 8, AddressSpace::Local),
    (Ipv4Addr::new(172, 16, 0, 0), 12, AddressSpace::Local),
    (Ipv4Addr::new(192, 168, 0, 0), 16, AddressSpace::Local),
    // Link-local (RFC 3927) and carrier-grade NAT's shared addresses
    // (RFC 6598).
    (Ipv4Addr::new(169, 254, 0, 0), 16, AddressSpace::Local),
    (Ipv4Addr::new(100, 64, 0, 0), 10, AddressSpace::Local),
];
const V6_BLOCKS: [(Ipv6Addr, u8, AddressSpace); 7] = [
    (Ipv6Addr::UNSPECIFIED, 128, AddressSpace::Loopback),
    (Ipv6Addr::LOCALHOST, 128, AddressSpace::Loopback),
    // Unique local (RFC 4193), link-local (RFC 4291 section 2.5.6) and the
    // old site-local (RFC 3879).
    (Ipv6Addr::new(0xFC00, 0, 0, 0, 0, 0, 0, 0), 7, AddressSpace::Local),
    (Ipv6Addr::new(0xFE80, 0, 0, 0, 0, 0, 0, 0), 10, AddressSpace::Local),
    (Ipv6Addr::new(0xFEC0, 0, 0, 0, 0, 0, 0, 0), 10, AddressSpace::Local),
    // Documentation (RFC 3849, RFC 9637).
    (Ipv6Addr::new(0x2001, 0x0DB8, 0, 0, 0, 0, 0, 0), 32, AddressSpace::Local),
    (Ipv6Addr::new(0x3FFF, 0, 0, 0, 0, 0, 0, 0), 20, AddressSpace::Local),
];

/// An address as a number of its family's width, and that width.
fn bits(ip: IpAddr) -> (u128, u8) {
    match ip {
        IpAddr::V4(address) => (u128::from(address.to_bits()), V4_BITS),
        IpAddr::V6(address) => (address.to_bits(), V6_BITS),
    }
}

/// The first and last addresses of the block of `network` and `prefix`,
/// as numbers of the family's width; `prefix` is at most the width.
fn span(network: IpAddr, prefix: u8) -> (u128, u128) {
    let (first, width) = bits(network);
    let host_bits = width.saturating_sub(prefix);
    let hosts = 1_u128.checked_shl(u32::from(host_bits)).map_or(u128::MAX, |count| count.saturating_sub(1));
    (first, first.saturating_add(hosts))
}

/// Whether the block of `network` and `prefix` holds `ip`, of the same
/// family.
fn holds(network: IpAddr, prefix: u8, ip: IpAddr) -> bool {
    if network.is_ipv4() != ip.is_ipv4() {
        return false;
    }
    let (first, last) = span(network, prefix);
    let (number, _) = bits(ip);
    (first..=last).contains(&number)
}

/// The non-public blocks of `ip`'s family.
fn blocks_of(ip: IpAddr) -> Vec<(IpAddr, u8, AddressSpace)> {
    match ip {
        IpAddr::V4(_) => V4_BLOCKS.iter().map(|&(network, prefix, space)| (IpAddr::V4(network), prefix, space)).collect(),
        IpAddr::V6(_) => V6_BLOCKS.iter().map(|&(network, prefix, space)| (IpAddr::V6(network), prefix, space)).collect(),
    }
}

/// The address space of `ip` by DEC-7315 item 5's list alone; an IPv4
/// address written as IPv6 is the IPv4 address. The web client adds the
/// engine's wider list of local ranges to it.
#[must_use]
pub fn listed_space(ip: IpAddr) -> AddressSpace {
    let ip = ip.to_canonical();
    blocks_of(ip).into_iter().find(|&(network, prefix, _)| holds(network, prefix, ip)).map_or(AddressSpace::Public, |(_, _, space)| space)
}

/// Whether every address from `first` to `last`, of `ip`'s family, is in
/// a non-public block: the blocks, merged where they meet (`::` and `::1`,
/// `fe80::/10` and `fec0::/10`), hold the whole span.
fn all_non_public(ip: IpAddr, first: u128, last: u128) -> bool {
    let mut spans: Vec<(u128, u128)> = blocks_of(ip).into_iter().map(|(network, prefix, _)| span(network, prefix)).collect();
    spans.sort_unstable();
    let mut merged: Vec<(u128, u128)> = Vec::new();
    for (start, end) in spans {
        match merged.last_mut() {
            Some((_, merged_end)) if start <= merged_end.saturating_add(1) => *merged_end = (*merged_end).max(end),
            _ => merged.push((start, end)),
        }
    }
    merged.iter().any(|&(start, end)| start <= first && last <= end)
}

/// One item of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// Every loopback and local address.
    All,
    /// This computer: the loopback space.
    Localhost,
    /// One address.
    Address(IpAddr),
    /// A range: its network address and prefix length.
    Range(IpAddr, u8),
}

/// How many of each kind a list allows, for the trusted strip's words.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Everything local is allowed.
    pub all: bool,
    /// This computer is allowed.
    pub localhost: bool,
    /// The single addresses.
    pub addresses: usize,
    /// The ranges.
    pub ranges: usize,
    /// A page is opened from a local address only when it is among
    /// [`LocalAccess::engine_addresses`], though scripts may reach more
    /// (DEC-7466 version 4, point 3).
    pub page_loads_narrower: bool,
}

/// The local access the browser was started with: present only when
/// [`FLAG`] was given, and never empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalAccess {
    items: Vec<Item>,
}

/// The forms an item may take, for every refusal's message.
const FORMS: &str = "each item is `all`, `localhost`, one IP address such as 192.168.1.10 or fd00::5, or a range such as 192.168.1.0/24 or fd00::/64";

impl LocalAccess {
    /// Reads every use of the flag on a command line, each `value` the
    /// text after `=`: their items add up, and `all` among them means
    /// all.
    ///
    /// # Errors
    /// The message to print, naming the item and the forms allowed, when
    /// any item is none of them or the items are more than
    /// [`MAX_ITEMS`]: the browser does not start.
    pub fn parse<'a>(values: impl IntoIterator<Item = &'a str>) -> Result<Self, String> {
        let mut items = Vec::new();
        for value in values {
            for text in value.split(',') {
                let item = item(text)?;
                if items.len() >= MAX_ITEMS {
                    return Err(format!("{FLAG}: more than {MAX_ITEMS} items"));
                }
                if !items.contains(&item) {
                    items.push(item);
                }
            }
        }
        if items.contains(&Item::All) {
            items = vec![Item::All];
        }
        Ok(Self { items })
    }

    /// The items, as read.
    #[must_use]
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// Whether the list allows `ip`. A public address is not the list's
    /// to allow or refuse, and is not asked about.
    #[must_use]
    pub fn allows(&self, ip: IpAddr) -> bool {
        let ip = ip.to_canonical();
        self.items.iter().any(|&item| match item {
            Item::All => true,
            Item::Localhost => listed_space(ip) == AddressSpace::Loopback,
            Item::Address(address) => address == ip,
            Item::Range(network, prefix) => holds(network, prefix, ip),
        })
    }

    /// The one argument a fetcher or web client is started with, which
    /// [`LocalAccess::parse`] reads back as this list.
    #[must_use]
    pub fn argument(&self) -> String {
        let mut argument = format!("{FLAG}=");
        for (place, item) in self.items.iter().enumerate() {
            if place > 0 {
                argument.push(',');
            }
            let _ = match item {
                Item::All => write!(argument, "{ALL}"),
                Item::Localhost => write!(argument, "{LOCALHOST}"),
                Item::Address(address) => write!(argument, "{address}"),
                Item::Range(network, prefix) => write!(argument, "{network}/{prefix}"),
            };
        }
        argument
    }

    /// The exact addresses the engine's own check of a page load is
    /// given, at most [`ENGINE_ADDRESSES`]: each single address, and for
    /// `localhost` and for `all` 127.0.0.1 and `::1`, where a developer's
    /// server listens. A range gives it none.
    #[must_use]
    pub fn engine_addresses(&self) -> Vec<IpAddr> {
        let mut addresses = Vec::new();
        for &item in &self.items {
            let given: &[IpAddr] = match item {
                Item::All | Item::Localhost => &LOCALHOST_ADDRESSES,
                Item::Address(ref address) => core::slice::from_ref(address),
                Item::Range(..) => &[],
            };
            for &address in given {
                if !addresses.contains(&address) {
                    addresses.push(address);
                }
            }
        }
        addresses.truncate(ENGINE_ADDRESSES);
        addresses
    }

    /// How many of each kind the list allows, and whether page loads are
    /// allowed fewer addresses than scripts.
    #[must_use]
    pub fn summary(&self) -> Summary {
        let mut summary = Summary::default();
        let mut exact = 0_usize;
        for &item in &self.items {
            match item {
                Item::All => summary.all = true,
                Item::Localhost => {
                    summary.localhost = true;
                    exact = exact.saturating_add(LOCALHOST_ADDRESSES.len());
                }
                Item::Address(_) => {
                    summary.addresses = summary.addresses.saturating_add(1);
                    exact = exact.saturating_add(1);
                }
                Item::Range(..) => summary.ranges = summary.ranges.saturating_add(1),
            }
        }
        // `localhost` is the whole loopback space to a script, two of its
        // addresses to the engine.
        summary.page_loads_narrower = summary.all || summary.ranges > 0 || summary.localhost || exact > ENGINE_ADDRESSES;
        summary
    }
}

/// One item of the list, or the message that refuses it.
fn item(text: &str) -> Result<Item, String> {
    let refuse = |why: &str| Err(format!("{FLAG}: `{text}` {why}; {FORMS}"));
    if text.is_empty() {
        return Err(format!("{FLAG}: an empty item; {FORMS}"));
    }
    if text.len() > MAX_ITEM_TEXT {
        let shown: String = text.chars().take(MAX_ITEM_TEXT).collect();
        return Err(format!("{FLAG}: `{shown}…` is too long to be an item; {FORMS}"));
    }
    match text {
        ALL => return Ok(Item::All),
        LOCALHOST => return Ok(Item::Localhost),
        _ => {}
    }
    let Some((address, prefix)) = text.split_once('/') else {
        let Ok(address) = text.parse::<IpAddr>() else { return refuse("is not an item") };
        if address.to_canonical() != address {
            return refuse("is an IPv4 address written as IPv6: write it as IPv4");
        }
        if listed_space(address) == AddressSpace::Public {
            return refuse("is a public address: the flag allows only loopback and local addresses");
        }
        return Ok(Item::Address(address));
    };
    let Ok(network) = address.parse::<IpAddr>() else { return refuse("is not a range: its address is not an IP address") };
    let width = bits(network).1;
    // Digits alone: `+8` and ` 8` are no prefix length.
    let prefix = prefix.parse::<u8>().ok().filter(|_| !prefix.is_empty() && prefix.bytes().all(|byte| byte.is_ascii_digit()));
    let Some(prefix) = prefix.filter(|&prefix| prefix <= width) else {
        return refuse(&format!("has no prefix length of 0 to {width}"));
    };
    if network.to_canonical() != network {
        return refuse("is a range of IPv4 addresses written as IPv6: write it as IPv4");
    }
    let (first, last) = span(network, prefix);
    let lowest = first & !(last.saturating_sub(first));
    if lowest != first {
        let start = match network {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::from_bits(u32::try_from(lowest).unwrap_or_default())),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::from_bits(lowest)),
        };
        return refuse(&format!("does not start at its network's address: write {start}/{prefix}"));
    }
    // A range wholly of loopback and local addresses covers some of them,
    // so the one check refuses both a range that reaches a public address
    // and one that covers nothing local (DEC-7466 item 2).
    if !all_non_public(network, first, last) {
        return refuse("includes public addresses: the flag allows only loopback and local addresses");
    }
    Ok(Item::Range(network, prefix))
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
