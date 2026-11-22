//! The gateway's connect step and lookups through the broker (DEC-7469,
//! DEC-7502): this process has no network of its own on any platform, so
//! every name is looked up, and every socket connected, by the broker on
//! the connector channel it started the process with, which judges each
//! by the one rule again outside this process. The gateway in front
//! (`crate::gateway`, DEC-7470 layer 1) judges first.
//!
//! [`BrokerStep`] is the engine's `Connector` the gateway holds in place of
//! the engine's `SystemConnector`, and the phone keyboard's.

// This crate's unit tests have no broker; the gateway uses the engine's own
// step there.
#![cfg_attr(test, allow(dead_code, reason = "this crate's unit tests have no broker"))]

use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::time::Instant;

use confine::broker::connect::{CONNECT_DEADLINE, Failed, Refusal, connector};
use neoteletext_local_access::{Access, NameRefusal};
use neoteletext_transport::{Connector, LocalRefusal, Purpose, ReachError, Reached};

/// The broker's own deadline for one connection is the engine's connect
/// limit, which the fetcher's opening keeps too.
const _: () = assert!(
    CONNECT_DEADLINE.as_micros() == neoteletext_web::consts::DEFAULT_CONNECT_TIMEOUT_US as u128,
    "the broker works on a connection as long as the fetcher waits for it"
);

/// When an answer is given up on: the broker's own deadline from now.
fn until() -> Instant {
    let now = Instant::now();
    now.checked_add(CONNECT_DEADLINE).unwrap_or(now)
}

/// The engine's word for the broker's refusal of `host`, or its failure.
fn reach_error(host: &str, failed: Failed) -> ReachError {
    let refused = |refusal| ReachError::Refused { host: host.to_owned(), refusal };
    let by_address =
        |access: Access| host.parse().map_or_else(|_| refused(LocalRefusal::Name(NameRefusal::Local)), |ip| refused(LocalRefusal::Address(ip, access)));
    match failed {
        Failed::Refused(Refusal::LocalName) => refused(LocalRefusal::Name(NameRefusal::Local)),
        Failed::Refused(Refusal::LocalRefused) => by_address(Access::NoFlag),
        Failed::Refused(Refusal::NotListed) => by_address(Access::NotListed),
        Failed::Refused(Refusal::NeedsPermission) => by_address(Access::NeedsLocalNetwork),
        Failed::Refused(Refusal::NoSuchName) => ReachError::NoAddress { host: host.to_owned() },
        other => ReachError::Connect { name: host.to_owned(), error: std::io::Error::other(other.to_string()) },
    }
}

/// The addresses `host` resolves to, through the system resolver in the
/// broker.
///
/// # Errors
/// When the broker refused the name or the resolver found none.
pub(crate) fn lookup(host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
    let found = connector().and_then(|connector| connector.lookup(host, port, until()));
    found.map_err(|failed| std::io::Error::other(failed.to_string()))
}

/// A socket to the proxy this process was started with, for the checked
/// address `destination` (DEC-637 version 4): the broker judges the
/// destination again and connects the proxy's own address and port.
///
/// # Errors
/// The broker's refusal or failure.
pub(crate) fn through_proxy(destination: SocketAddr) -> Result<TcpStream, ReachError> {
    let host = destination.ip().to_string();
    let reached = connector().and_then(|connector| connector.through_proxy(&host, destination.port(), until()));
    reached.map(|(socket, _)| socket).map_err(|failed| reach_error(&host, failed))
}

/// The connect step through the broker.
#[derive(Clone, Copy, Debug, Default)]
pub struct BrokerStep;

impl Connector for BrokerStep {
    fn connect_tcp(&self, host: &str, port: u16, _purpose: Purpose) -> Result<Reached, ReachError> {
        let reached = connector().and_then(|connector| connector.tcp(host, port, until()));
        let (socket, peer) = reached.map_err(|failed| reach_error(host, failed))?;
        Ok(Reached { socket, peer, early: Vec::new() })
    }

    fn connect_udp(&self, host: &str, port: u16, _purpose: Purpose) -> Result<(UdpSocket, SocketAddr), ReachError> {
        let reached = connector().and_then(|connector| connector.udp(host, port, until()));
        reached.map_err(|failed| reach_error(host, failed))
    }
}
