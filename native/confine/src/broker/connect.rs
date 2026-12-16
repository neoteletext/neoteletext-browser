//! The broker's connections for the network processes (DEC-7469, DEC-7502):
//! each process of the fetcher program and the updater has a connector
//! channel of its own to the broker, on which it asks for every connection
//! it needs; the broker resolves the name through the system resolver,
//! judges every address by the one rule, connects, judges the peer again,
//! logs what touched this computer or the local network, and hands the
//! connected socket over. The process itself has no network (REQ-7490).
//!
//! This module is the channel's wire format: the request the broker reads
//! from a process that may be compromised, read strictly and fuzzed
//! (`broker_connect_requests`), and the answer.

use std::fmt;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use super::frame;
use super::wire::Fields;

mod client;
mod server;

#[cfg(all(unix, feature = "test-support"))]
pub use client::serve_this_process;
pub use client::{Connector, Failed, connector};
pub(super) use server::proxy_address;
pub use server::{
    BROKER_LOG_WINDOW, CONNECT_DEADLINE, Grant, HANDS_UDP, Judge, LOOKUP_WINDOW, MAX_BROKER_CONNECTS_UNDER_WAY, MAX_BROKER_LOG_LINES, MAX_CONNECTS_UNDER_WAY,
    MAX_NEW_NAMES_PER_WINDOW, Verdict, serve_connector,
};

/// The variable that names the helper's end of its connector channel: a
/// descriptor number on Linux and macOS, two handle values on Windows.
pub(crate) const CONNECTOR_VARIABLE: &str = "NEOTELETEXT_CONNECTOR_CHANNEL";

/// The longest host a request names: the longest domain name in its text
/// form (RFC 1035 section 2.3.4, 255 octets on the wire less the first
/// length and the root), which also holds every IPv6 address written out.
pub const MAX_HOST_BYTES: usize = 253;
/// A request's frame kind.
const KIND_CONNECT: u8 = 1;
/// An answer's: connected, the socket with it.
const KIND_CONNECTED: u8 = 2;
/// An answer's: refused, and why.
const KIND_REFUSED: u8 = 3;
/// An answer's: the addresses a name resolved to, for a lookup.
const KIND_RESOLVED: u8 = 4;
/// The most addresses a lookup's answer carries: far more than a name has
/// in practice (a happy-eyeballs client tries a handful), and few enough
/// that an answer stays small; any more are left out.
pub const MAX_RESOLVED_ADDRESSES: usize = 16;
/// The longest request: its number, transport, purpose, port, the host's
/// length and the host.
pub const MAX_CONNECT_REQUEST: usize = 4 + 1 + 1 + 2 + 1 + MAX_HOST_BYTES;
/// An address as the answer writes it: its family, its octets and its port.
const ADDRESS_BYTES: usize = 1 + 16 + 2;
/// The most bytes of a duplicated socket's description an answer carries:
/// on Windows a `WSAPROTOCOL_INFOW`, 628 bytes, which the Windows side
/// asserts fits; empty elsewhere, where the socket travels as a descriptor.
pub const MAX_SOCKET_INFO: usize = 1024;
/// The longest answer: its number, the peer, the destination's flag and
/// address, and the socket's description with its length; a lookup's,
/// its number, a count and its addresses, is shorter.
pub const MAX_CONNECT_ANSWER: usize = 4 + ADDRESS_BYTES + 1 + ADDRESS_BYTES + 2 + MAX_SOCKET_INFO;
const _: () = assert!(4 + 1 + MAX_RESOLVED_ADDRESSES * ADDRESS_BYTES <= MAX_CONNECT_ANSWER, "a lookup's answer fits an answer");
/// The family codes of an address in an answer.
const FAMILY_V4: u8 = 4;
const FAMILY_V6: u8 = 6;

/// What a connection is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    /// A TCP connection.
    Tcp,
    /// A UDP socket connected to one peer (REQ-7491).
    Udp,
}

/// Where a connection goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// To the host itself.
    Direct,
    /// To the proxy the helper was started with, for the host named
    /// (DEC-637 version 4): the host is resolved and judged, and the
    /// answer says the address to ask the proxy for.
    Proxy,
    /// No connection: the host resolved through the system resolver for
    /// the process's own judging (the browser's gateway judges a whole
    /// answer before it asks for any address, REQ-7480); every address it
    /// then asks to connect to is judged here again.
    Lookup,
}

/// A request for a connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// The helper's number for it, echoed in the answer.
    pub id: u32,
    /// TCP or connected UDP.
    pub transport: Transport,
    /// Direct, or through the proxy.
    pub purpose: Purpose,
    /// The host: a name, or an address written out (IPv6 without
    /// brackets).
    pub host: String,
    /// The port, never 0.
    pub port: u16,
}

/// Why the broker refused a connection. A helper turns every one into its
/// one network error (DEC-7467 item 3); the reason goes to logs alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The address is on this computer or the local network, and
    /// `--allow-local-ips` allows none (DEC-7466 item 1).
    LocalRefused,
    /// The address is local and not among those `--allow-local-ips` names.
    NotListed,
    /// The page would need the viewer's permission (DEC-7315), which the
    /// browser does not yet ask for.
    NeedsPermission,
    /// The name is local, refused before any lookup (DEC-7467 item 3).
    LocalName,
    /// The name does not resolve.
    NoSuchName,
    /// No address allowed could be connected to.
    Unreachable,
    /// Not done by the deadline.
    TimedOut,
    /// Too many requests under way, or too many new names (REQ-7482).
    Busy,
    /// Not a connection this helper may have: UDP for a helper given no
    /// UDP port, another port, direct with a proxy set, through a proxy it
    /// was not given, or for the updater another host than its own.
    NotThisHelpers,
}

impl Refusal {
    const ALL: [Self; 9] = [
        Self::LocalRefused,
        Self::NotListed,
        Self::NeedsPermission,
        Self::LocalName,
        Self::NoSuchName,
        Self::Unreachable,
        Self::TimedOut,
        Self::Busy,
        Self::NotThisHelpers,
    ];

    fn code(self) -> u8 {
        match self {
            Self::LocalRefused => 1,
            Self::NotListed => 2,
            Self::NeedsPermission => 3,
            Self::LocalName => 4,
            Self::NoSuchName => 5,
            Self::Unreachable => 6,
            Self::TimedOut => 7,
            Self::Busy => 8,
            Self::NotThisHelpers => 9,
        }
    }

    fn of(code: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|refusal| refusal.code() == code)
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::LocalRefused => "local access is off (no --allow-local-ips)",
            Self::NotListed => "not among the local addresses allowed",
            Self::NeedsPermission => "needs the viewer's permission",
            Self::LocalName => "a local name, refused before lookup",
            Self::NoSuchName => "the name does not resolve",
            Self::Unreachable => "no address allowed could be reached",
            Self::TimedOut => "not connected in time",
            Self::Busy => "too many connections or new names at once",
            Self::NotThisHelpers => "not a connection this process may have",
        })
    }
}

/// The broker's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Connected: the socket travels with it.
    Connected {
        /// The request's number.
        id: u32,
        /// The address connected to: the host's, or the proxy's.
        peer: SocketAddr,
        /// Through a proxy, the destination's checked address, which the
        /// helper asks the proxy for in place of the name.
        destination: Option<SocketAddr>,
        /// On Windows the duplicated socket's description; empty elsewhere.
        socket_info: Vec<u8>,
    },
    /// The addresses a looked-up name resolved to, at most
    /// [`MAX_RESOLVED_ADDRESSES`].
    Resolved {
        /// The request's number.
        id: u32,
        /// Its addresses, in the resolver's order.
        addresses: Vec<SocketAddr>,
    },
    /// Refused.
    Refused {
        /// The request's number.
        id: u32,
        /// Why.
        refusal: Refusal,
    },
}

fn invalid(what: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

/// Whether `host` is a host a request may name: a name of letters, digits,
/// hyphens and dots (which also covers an IPv4 address), or an IPv6
/// address, at most [`MAX_HOST_BYTES`] long; nothing that a resolver or a
/// log could read as more than one name.
#[must_use]
pub fn is_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= MAX_HOST_BYTES
        && (host.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.') || host.parse::<Ipv6Addr>().is_ok())
}

/// A request as bytes.
///
/// # Errors
/// When the host is not one, or the port is 0.
pub fn encode_request(request: &Request) -> io::Result<Vec<u8>> {
    if !is_host(&request.host) || request.port == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a host and port a request may name"));
    }
    let mut payload = Vec::with_capacity(MAX_CONNECT_REQUEST);
    payload.extend_from_slice(&request.id.to_be_bytes());
    payload.push(match request.transport {
        Transport::Tcp => 1,
        Transport::Udp => 2,
    });
    payload.push(match request.purpose {
        Purpose::Direct => 1,
        Purpose::Proxy => 2,
        Purpose::Lookup => 3,
    });
    payload.extend_from_slice(&request.port.to_be_bytes());
    payload.push(u8::try_from(request.host.len()).map_err(|_| io::ErrorKind::InvalidInput)?);
    payload.extend_from_slice(request.host.as_bytes());
    frame(KIND_CONNECT, &payload)
}

/// A request read from its kind and payload, strictly: the broker's input
/// from a network process, which may be compromised.
///
/// # Errors
/// On anything but a well-formed request within its bounds.
pub fn decode_request(kind: u8, payload: &[u8]) -> io::Result<Request> {
    if kind != KIND_CONNECT || payload.len() > MAX_CONNECT_REQUEST {
        return Err(invalid("no such request"));
    }
    let mut fields = Fields(payload);
    let id = fields.u32()?;
    let transport = match fields.u8()? {
        1 => Transport::Tcp,
        2 => Transport::Udp,
        _ => return Err(invalid("no such transport")),
    };
    let purpose = match fields.u8()? {
        1 => Purpose::Direct,
        2 => Purpose::Proxy,
        3 => Purpose::Lookup,
        _ => return Err(invalid("no such purpose")),
    };
    let port = fields.u16()?;
    if port == 0 {
        return Err(invalid("port 0"));
    }
    let length = usize::from(fields.u8()?);
    let host = std::str::from_utf8(fields.take(length)?).map_err(|_| invalid("a host that is not text"))?;
    if !is_host(host) {
        return Err(invalid("not a host"));
    }
    fields.end()?;
    Ok(Request { id, transport, purpose, host: host.to_owned(), port })
}

pub(super) fn push_address(payload: &mut Vec<u8>, address: SocketAddr) {
    match address.ip().to_canonical() {
        IpAddr::V4(ip) => {
            payload.push(FAMILY_V4);
            payload.extend_from_slice(&ip.octets());
        }
        IpAddr::V6(ip) => {
            payload.push(FAMILY_V6);
            payload.extend_from_slice(&ip.octets());
        }
    }
    payload.extend_from_slice(&address.port().to_be_bytes());
}

pub(super) fn take_address(fields: &mut Fields<'_>) -> io::Result<SocketAddr> {
    let ip = match fields.u8()? {
        FAMILY_V4 => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(fields.take(4)?).map_err(|_| invalid("an address"))?)),
        FAMILY_V6 => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(fields.take(16)?).map_err(|_| invalid("an address"))?)),
        _ => return Err(invalid("no such family")),
    };
    Ok(SocketAddr::new(ip, fields.u16()?))
}

/// An answer as bytes.
///
/// # Errors
/// When the socket's description is longer than [`MAX_SOCKET_INFO`].
pub fn encode_answer(answer: &Answer) -> io::Result<Vec<u8>> {
    let mut payload = Vec::new();
    match answer {
        Answer::Connected { id, peer, destination, socket_info } => {
            if socket_info.len() > MAX_SOCKET_INFO {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "a socket's description too long"));
            }
            payload.extend_from_slice(&id.to_be_bytes());
            push_address(&mut payload, *peer);
            match destination {
                Some(destination) => {
                    payload.push(1);
                    push_address(&mut payload, *destination);
                }
                None => payload.push(0),
            }
            payload.extend_from_slice(&u16::try_from(socket_info.len()).map_err(|_| io::ErrorKind::InvalidInput)?.to_be_bytes());
            payload.extend_from_slice(socket_info);
            frame(KIND_CONNECTED, &payload)
        }
        Answer::Resolved { id, addresses } => {
            if addresses.len() > MAX_RESOLVED_ADDRESSES {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "too many addresses"));
            }
            payload.extend_from_slice(&id.to_be_bytes());
            payload.push(u8::try_from(addresses.len()).map_err(|_| io::ErrorKind::InvalidInput)?);
            for address in addresses {
                push_address(&mut payload, *address);
            }
            frame(KIND_RESOLVED, &payload)
        }
        Answer::Refused { id, refusal } => {
            payload.extend_from_slice(&id.to_be_bytes());
            payload.push(refusal.code());
            frame(KIND_REFUSED, &payload)
        }
    }
}

/// An answer read from its kind and payload, strictly.
///
/// # Errors
/// On anything but a well-formed answer.
pub fn decode_answer(kind: u8, payload: &[u8]) -> io::Result<Answer> {
    if payload.len() > MAX_CONNECT_ANSWER {
        return Err(invalid("an answer too long"));
    }
    let mut fields = Fields(payload);
    let answer = match kind {
        KIND_CONNECTED => {
            let id = fields.u32()?;
            let peer = take_address(&mut fields)?;
            let destination = if fields.flag()? { Some(take_address(&mut fields)?) } else { None };
            let length = usize::from(fields.u16()?);
            if length > MAX_SOCKET_INFO {
                return Err(invalid("a socket's description too long"));
            }
            let socket_info = fields.take(length)?.to_vec();
            Answer::Connected { id, peer, destination, socket_info }
        }
        KIND_RESOLVED => {
            let id = fields.u32()?;
            let count = usize::from(fields.u8()?);
            if count > MAX_RESOLVED_ADDRESSES {
                return Err(invalid("too many addresses"));
            }
            let addresses = (0..count).map(|_| take_address(&mut fields)).collect::<io::Result<Vec<_>>>()?;
            Answer::Resolved { id, addresses }
        }
        KIND_REFUSED => {
            let id = fields.u32()?;
            let refusal = Refusal::of(fields.u8()?).ok_or_else(|| invalid("no such refusal"))?;
            Answer::Refused { id, refusal }
        }
        _ => return Err(invalid("no such answer")),
    };
    fields.end()?;
    Ok(answer)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, reason = "a test")]
mod tests {
    use super::*;
    use crate::broker::HEADER_BYTES;

    fn request(host: &str) -> Request {
        Request { id: 7, transport: Transport::Tcp, purpose: Purpose::Direct, host: host.to_owned(), port: 443 }
    }

    /// DEC-7502 item 2: every request and answer round trips, the longest
    /// host among them.
    #[test]
    fn every_request_and_answer_round_trips() {
        for request in [
            request("a.example"),
            request(&"a".repeat(MAX_HOST_BYTES)),
            request("2001:db8::1"),
            Request { id: u32::MAX, transport: Transport::Udp, purpose: Purpose::Direct, host: "192.0.2.1".into(), port: 1 },
            Request { id: 0, transport: Transport::Tcp, purpose: Purpose::Proxy, host: "b.example".into(), port: u16::MAX },
            Request { id: 5, transport: Transport::Tcp, purpose: Purpose::Lookup, host: "c.example".into(), port: 443 },
        ] {
            let bytes = encode_request(&request).unwrap();
            assert!(bytes.len() - HEADER_BYTES <= MAX_CONNECT_REQUEST);
            assert_eq!(decode_request(bytes[0], &bytes[HEADER_BYTES..]).unwrap(), request);
        }
        let v6: SocketAddr = "[2001:db8::7]:8443".parse().unwrap();
        for answer in [
            Answer::Connected { id: 1, peer: "192.0.2.9:443".parse().unwrap(), destination: None, socket_info: Vec::new() },
            Answer::Connected { id: 2, peer: v6, destination: Some("198.51.100.4:80".parse().unwrap()), socket_info: vec![7; MAX_SOCKET_INFO] },
            Answer::Refused { id: 3, refusal: Refusal::NotThisHelpers },
            Answer::Resolved { id: 4, addresses: vec![v6; MAX_RESOLVED_ADDRESSES] },
            Answer::Resolved { id: 5, addresses: Vec::new() },
        ] {
            let bytes = encode_answer(&answer).unwrap();
            assert!(bytes.len() - HEADER_BYTES <= MAX_CONNECT_ANSWER);
            assert_eq!(decode_answer(bytes[0], &bytes[HEADER_BYTES..]).unwrap(), answer);
        }
        for refusal in Refusal::ALL {
            assert_eq!(Refusal::of(refusal.code()), Some(refusal));
        }
    }

    /// DEC-7502 item 2, REQ-7489: the request's reader holds every bound,
    /// and refuses any host a resolver or a log could read as more than a
    /// name. On the code before there was no such request.
    #[test]
    fn a_connect_request_out_of_bounds_is_refused() {
        let good = encode_request(&request("a.example")).unwrap();
        let payload = &good[HEADER_BYTES..];
        assert!(decode_request(KIND_CONNECT, payload).is_ok());
        assert!(decode_request(KIND_CONNECTED, payload).is_err(), "not a request's kind");
        let mut longer = payload.to_vec();
        longer.push(0);
        assert!(decode_request(KIND_CONNECT, &longer).is_err(), "bytes left over");
        assert!(decode_request(KIND_CONNECT, &payload[..payload.len() - 1]).is_err(), "short");
        let with = |offset: usize, byte: u8| {
            let mut changed = payload.to_vec();
            changed[offset] = byte;
            decode_request(KIND_CONNECT, &changed)
        };
        assert!(with(4, 3).is_err(), "no such transport");
        assert!(with(5, 0).is_err(), "no such purpose");
        assert!(with(5, 4).is_err(), "no such purpose");
        let mut many = vec![0, 0, 0, 1, u8::try_from(MAX_RESOLVED_ADDRESSES + 1).unwrap()];
        many.extend(std::iter::repeat_n([4, 192, 0, 2, 1, 0, 80], MAX_RESOLVED_ADDRESSES + 1).flatten());
        assert!(decode_answer(KIND_RESOLVED, &many).is_err(), "more addresses than the bound");
        assert!(with(6, 0).and(with(7, 0)).is_ok(), "port 443 with either byte cleared is not 0");
        let mut zero_port = payload.to_vec();
        zero_port[6..8].copy_from_slice(&[0, 0]);
        assert!(decode_request(KIND_CONNECT, &zero_port).is_err(), "port 0");
        for host in ["", "a b", "a/b", "a\nb", "a%00", "[::1]", "a:b", "é.example", "a_b.example"] {
            assert!(!is_host(host), "{host:?}");
            assert!(encode_request(&request(host)).is_err(), "{host:?}");
            let mut forged = payload[..8].to_vec();
            forged.push(u8::try_from(host.len()).unwrap());
            forged.extend_from_slice(host.as_bytes());
            assert!(decode_request(KIND_CONNECT, &forged).is_err(), "{host:?} read");
        }
        assert!(!is_host(&"a".repeat(MAX_HOST_BYTES + 1)));
        let mut too_long = payload[..8].to_vec();
        too_long.push(u8::MAX);
        too_long.extend_from_slice(&[b'a'; 255]);
        assert!(decode_request(KIND_CONNECT, &too_long).is_err(), "a host beyond the bound");
        assert!(decode_answer(KIND_REFUSED, &[0, 0, 0, 1, 0]).is_err(), "no such refusal");
        assert!(decode_answer(KIND_CONNECTED, &[0, 0, 0, 1, 5]).is_err(), "no such family");
    }
}
