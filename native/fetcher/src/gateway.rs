//! The gateway: the one place this program looks a name up and makes a
//! connection (the browser's DEC-7470 item 1, TODO-7497). Both of its
//! paths, the channel fetcher's transport and shared HTTP/3 connection,
//! and the web client, go through it, in two layers that share the one
//! rule (`crate::web::local`, the engine's `neoteletext-local-access`):
//!
//! 1. in front, here and in each path, the host is judged before any
//!    lookup (REQ-7478), the new names a process looks up are bounded
//!    (REQ-7482), the system resolver is asked by [`system_lookup`] alone,
//!    every address of the answer is judged by the rule for the asker,
//!    the whole answer refused if any is (REQ-7480), and every local
//!    request logged (DEC-7466 item 4);
//! 2. the connect step, [`Gateway::connect_tcp_to`],
//!    [`Gateway::connect_udp_to`] and [`Gateway::connect_proxy`], one call
//!    each to a [`Connector`] the gateway holds: today the engine's
//!    `SystemConnector`, which judges the checked address again by the
//!    same rule and connects; the broker's connector takes its place when
//!    the network processes lose their own network (DEC-7469, TODO-7468).
//!    Through a proxy the step reaches the proxy's own address and port,
//!    resolved once at start, and the caller asks it for the checked
//!    address with the engine's tunnel, never the name (DEC-637 version
//!    4), under its own deadline and cancelling (finding F-63).
//!
//! The address reached is judged once more, in front, after the step.

use std::net::{IpAddr, SocketAddr, TcpStream, UdpSocket};
use std::sync::Arc;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

#[cfg(test)]
use neoteletext_transport::SystemConnector;
use neoteletext_transport::{Connector, Purpose, ReachError, Reached};
use neoteletext_web::proxy::{Proxy, ProxyKind};
use protocol::local_access::LocalAccess;
#[cfg(test)]
use protocol::web::AddressSpace;

use crate::web::local::HostCheck;
#[cfg(test)]
use crate::web::local::space_of;

/// The window the bound on new names counts over (REQ-7482).
pub(crate) const LOOKUP_WINDOW: Duration = Duration::from_secs(10);
/// The most distinct names one process looks up in a [`LOOKUP_WINDOW`]
/// (REQ-7482, proposed there on 23 November 2026): several times what a
/// channel page and its script name, while a page that encodes data in the
/// names it looks up is held to about three new names a second. To be
/// measured against the example channel before it is fixed (TODO-7497).
pub(crate) const MAX_NEW_NAMES_PER_WINDOW: usize = 32;

/// The names looked up in the window under way, and how many were refused.
#[derive(Debug, Default)]
pub(crate) struct Lookups {
    state: Mutex<Window>,
}

#[derive(Debug, Default)]
struct Window {
    since: Option<Instant>,
    names: Vec<String>,
    refused: u64,
}

impl Lookups {
    /// Whether `name` may be looked up at `now`: a name already looked up
    /// in the window may always be again; a new one while fewer than
    /// [`MAX_NEW_NAMES_PER_WINDOW`] have been. The first refusal of a
    /// window, and the count of them when the window ends, go to the
    /// browser's own log (the process's standard error, which the browser
    /// keeps).
    pub(crate) fn admit(&self, name: &str, now: Instant) -> bool {
        let mut window = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if window.since.is_none_or(|since| now.saturating_duration_since(since) >= LOOKUP_WINDOW) {
            if window.refused > 0 {
                eprintln!(
                    "neoteletext-fetcher: {} name lookups were refused in {} seconds, past {MAX_NEW_NAMES_PER_WINDOW} new names",
                    window.refused,
                    LOOKUP_WINDOW.as_secs()
                );
            }
            *window = Window { since: Some(now), names: Vec::new(), refused: 0 };
        }
        let name = name.trim_end_matches('.').to_ascii_lowercase();
        if window.names.contains(&name) {
            return true;
        }
        if window.names.len() >= MAX_NEW_NAMES_PER_WINDOW {
            if window.refused == 0 {
                eprintln!(
                    "neoteletext-fetcher: a name lookup was refused: more than {MAX_NEW_NAMES_PER_WINDOW} new names in {} seconds",
                    LOOKUP_WINDOW.as_secs()
                );
            }
            window.refused = window.refused.saturating_add(1);
            return false;
        }
        window.names.push(name);
        true
    }
}

/// What a host is to the gateway before any lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Judged {
    /// An address written out, never given to the resolver; judged as any
    /// address is.
    Address(IpAddr),
    /// A name to resolve, within the bound on new names.
    Resolve,
    /// Refused before any lookup (REQ-7478): the caller records it.
    Refused,
    /// Past the bound on new names (REQ-7482).
    Busy,
}

/// The addresses the system resolver gives `host` and `port`: the one
/// place this program asks it (DEC-7470 item 1, DEC-7467 item 1). Only a
/// name the gateway judged is given to it.
///
/// # Errors
/// What the resolver said.
pub(crate) fn system_lookup(host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
    // The process has no resolver of its own: the broker asks the system's
    // for it (DEC-7502), and judges the name first.
    #[cfg(not(test))]
    return crate::sockets::lookup(host, port);
    // This crate's unit tests have no broker.
    #[cfg(test)]
    {
        #[expect(clippy::disallowed_methods, reason = "network: the system resolver in this crate's unit tests, which have no broker")]
        let answer = std::net::ToSocketAddrs::to_socket_addrs(&(host, port));
        answer.map(Iterator::collect)
    }
}

/// The proxy every connection goes through, as configured: its kind, its
/// address and port as resolved at start, and the connect step that
/// reaches that address and port alone (DEC-637 version 4 item 3).
pub(crate) struct ConfiguredProxy {
    /// HTTP or SOCKS5.
    pub(crate) kind: ProxyKind,
    /// The one address and port reached as the proxy.
    pub(crate) address: SocketAddr,
    /// In this crate's tests, the engine's step to it; the broker's is
    /// given the destination instead (`Gateway::connect_proxy`).
    #[cfg(test)]
    step: Arc<dyn Connector>,
}

/// Why the gateway could not be given its proxy.
#[derive(Debug)]
pub(crate) struct ProxyUnreachable(String);

impl std::fmt::Display for ProxyUnreachable {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// The gateway of one process: the local access it was started with, the
/// bound on its lookups, its connect step, and the proxy.
pub struct Gateway {
    access: Option<LocalAccess>,
    lookups: Lookups,
    step: Arc<dyn Connector>,
    /// `Some(Ok)` with a proxy, `Some(Err)` when one is set and its name
    /// did not resolve at start: nothing then goes direct instead
    /// (requirement 19.10), and every connection fails as the proxy's.
    proxy: Option<Result<ConfiguredProxy, ProxyUnreachable>>,
}

impl std::fmt::Debug for Gateway {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Gateway").field("access", &self.access).field("proxy", &self.proxy_address()).finish_non_exhaustive()
    }
}

impl Gateway {
    /// The gateway of a process started with the local access `access`
    /// (none without `--allow-local-ips`) and the proxy `proxy`, whose
    /// connect step is the engine's `SystemConnector` by the same rule.
    /// The proxy's name is resolved now, once (DEC-637 version 4 item 3),
    /// and its first address and port alone are reached as the proxy, by
    /// a connector of their own; a name that does not resolve fails every
    /// connection as the proxy's, said in the browser's log.
    #[must_use]
    pub fn new(access: Option<&LocalAccess>, proxy: Option<&Proxy>) -> Self {
        // The process has no network of its own: its step is the broker's
        // (DEC-7469, DEC-7502), and the proxy's address is resolved there.
        #[cfg(not(test))]
        {
            let proxy = proxy.map(|proxy| {
                let address = crate::sockets::lookup(&proxy.host, proxy.port)
                    .ok()
                    .and_then(|addresses| addresses.first().copied())
                    .ok_or_else(|| ProxyUnreachable(format!("{}: no address", proxy.host)));
                if let Err(error) = &address {
                    eprintln!("neoteletext-fetcher: no connection can be made through the proxy: {error}");
                }
                address.map(|address| ConfiguredProxy { kind: proxy.kind, address })
            });
            Self { access: access.cloned(), lookups: Lookups::default(), step: Arc::new(crate::sockets::BrokerStep::default()), proxy }
        }
        #[cfg(test)]
        Self::own(access, proxy)
    }

    /// The gateway with the engine's own step, in this crate's tests.
    #[cfg(test)]
    fn own(access: Option<&LocalAccess>, proxy: Option<&Proxy>) -> Self {
        let list = access.map(LocalAccess::list);
        let step: Arc<dyn Connector> = match SystemConnector::new(list, None) {
            Ok(step) => Arc::new(step),
            // With no proxy there is nothing to resolve, so this is not met.
            Err(_) => Arc::new(Unreachable),
        };
        let proxy = proxy.map(|proxy| {
            let configured = Self::configured(proxy);
            if let Err(error) = &configured {
                eprintln!("neoteletext-fetcher: no connection can be made through the proxy: {error}");
            }
            configured
        });
        Self { access: access.cloned(), lookups: Lookups::default(), step, proxy }
    }

    /// The proxy resolved, and the connector that reaches its address and
    /// port alone: no list when the address is public, else a list of that
    /// one address, whatever the browser's own list says.
    #[cfg(test)]
    fn configured(proxy: &Proxy) -> Result<ConfiguredProxy, ProxyUnreachable> {
        let resolved = SystemConnector::new(None, Some(proxy)).map_err(|error| ProxyUnreachable(error.to_string()))?;
        let address = resolved.proxy_address().ok_or_else(|| ProxyUnreachable(format!("{}: no address", proxy.host)))?;
        let own = (space_of(address.ip()) != AddressSpace::Public)
            .then(|| LocalAccess::parse([address.ip().to_canonical().to_string().as_str()]))
            .transpose()
            .map_err(ProxyUnreachable)?;
        let step = SystemConnector::new(own.as_ref().map(LocalAccess::list), None).map_err(|error| ProxyUnreachable(error.to_string()))?;
        Ok(ConfiguredProxy { kind: proxy.kind, address, step: Arc::new(step) })
    }

    /// The gateway with `step` as its connect step, the one call the
    /// broker's connector replaces (DEC-7469), and no proxy.
    #[must_use]
    pub fn with_step(access: Option<&LocalAccess>, step: Arc<dyn Connector>) -> Self {
        Self { access: access.cloned(), lookups: Lookups::default(), step, proxy: None }
    }

    /// The same gateway, its front judging by `access`: for a test whose
    /// servers on this computer stand for ones on the internet, which the
    /// connect step is given every local address to reach.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn judged_as(mut self, access: Option<&LocalAccess>) -> Self {
        self.access = access.cloned();
        self
    }

    /// The local access the process was started with.
    pub(crate) fn access(&self) -> Option<&LocalAccess> {
        self.access.as_ref()
    }

    /// Whether every connection goes through a proxy.
    pub(crate) const fn proxied(&self) -> bool {
        self.proxy.is_some()
    }

    /// The proxy's address as resolved at start, if a proxy is set and its
    /// name resolved.
    #[must_use]
    pub fn proxy_address(&self) -> Option<SocketAddr> {
        match &self.proxy {
            Some(Ok(proxy)) => Some(proxy.address),
            _ => None,
        }
    }

    /// What `host` is before any lookup, by the one rule, and whether a
    /// name may be looked up now.
    pub(crate) fn judge(&self, host: &str) -> Judged {
        match crate::web::local::judge_host(host, self.access.as_ref()) {
            HostCheck::Address(ip) => Judged::Address(ip),
            HostCheck::Refused(_) => Judged::Refused,
            HostCheck::Resolve if self.lookups.admit(host, Instant::now()) => Judged::Resolve,
            HostCheck::Resolve => Judged::Busy,
        }
    }

    /// The connect step for TCP: a socket to `target`, an address the
    /// front judged, by the connector the gateway holds, which judges it
    /// again. One call, which the broker's connector replaces.
    ///
    /// # Errors
    /// The connector's refusal or failure.
    pub(crate) fn connect_tcp_to(&self, target: SocketAddr, purpose: Purpose) -> Result<Reached, ReachError> {
        self.step.connect_tcp(&target.ip().to_string(), target.port(), purpose)
    }

    /// The connect step for UDP: a socket connected to `target`, an
    /// address the front judged. One call, as [`Self::connect_tcp_to`].
    ///
    /// # Errors
    /// The connector's refusal or failure.
    pub(crate) fn connect_udp_to(&self, target: SocketAddr, purpose: Purpose) -> Result<(UdpSocket, SocketAddr), ReachError> {
        self.step.connect_udp(&target.ip().to_string(), target.port(), purpose)
    }

    /// The connect step to the proxy for the checked address `destination`:
    /// a socket to its address and port alone, which nothing else may ask
    /// for as the proxy; the caller then asks it, within its own deadline,
    /// for `destination` with the engine's `neoteletext_web::proxy::tunnel`
    /// (DEC-637 version 4).
    ///
    /// # Errors
    /// No proxy is set or its name did not resolve; the connection failed.
    pub(crate) fn connect_proxy(&self, destination: SocketAddr, purpose: Purpose) -> Result<(TcpStream, ProxyKind), ReachError> {
        let proxy = match &self.proxy {
            Some(Ok(proxy)) => proxy,
            Some(Err(why)) => return Err(ReachError::NoAddress { host: why.to_string() }),
            None => return Err(ReachError::NoAddress { host: String::from("(no proxy)") }),
        };
        // The broker judges the destination again and connects the proxy's
        // own address and port, which it resolved itself (DEC-7502 item 5).
        #[cfg(not(test))]
        {
            let _ = purpose;
            crate::sockets::through_proxy(destination).map(|socket| (socket, proxy.kind))
        }
        #[cfg(test)]
        {
            let _ = destination;
            let reached = proxy.step.connect_tcp(&proxy.address.ip().to_string(), proxy.address.port(), purpose)?;
            if reached.peer != proxy.address {
                return Err(ReachError::Refused { host: proxy.address.to_string(), refusal: neoteletext_transport::LocalRefusal::Reached(reached.peer) });
            }
            Ok((reached.socket, proxy.kind))
        }
    }
}

/// The connect step's stand-in when the engine's could not be made, which
/// only a proxy's name can cause: nothing is connected.
#[cfg(test)]
struct Unreachable;

#[cfg(test)]
impl Connector for Unreachable {
    fn connect_tcp(&self, host: &str, _: u16, _: Purpose) -> Result<Reached, ReachError> {
        Err(ReachError::NoAddress { host: host.to_owned() })
    }

    fn connect_udp(&self, host: &str, _: u16, _: Purpose) -> Result<(UdpSocket, SocketAddr), ReachError> {
        Err(ReachError::NoAddress { host: host.to_owned() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// REQ-7482: 32 new names in a window are looked up and the 33rd is
    /// not; the same names again are not counted; after the window, new
    /// names are looked up again.
    #[test]
    fn new_names_are_bounded_in_each_window() {
        let lookups = Lookups::default();
        let start = Instant::now();
        let name = |n: usize| format!("n{n}.example");
        for n in 0..MAX_NEW_NAMES_PER_WINDOW {
            assert!(lookups.admit(&name(n), start), "{n}");
        }
        assert!(!lookups.admit(&name(MAX_NEW_NAMES_PER_WINDOW), start), "one past the bound");
        assert!(lookups.admit(&name(0), start) && lookups.admit("N1.EXAMPLE.", start), "a name already looked up, in any spelling");
        assert!(lookups.admit(&name(MAX_NEW_NAMES_PER_WINDOW), start + LOOKUP_WINDOW), "a new window");
    }
}
