//! Where this process's sockets come from: the broker, on the connector
//! channel it started the process with (DEC-7469, DEC-7502). The process
//! has no network of its own on any platform, resolves no name, and reaches
//! nothing the broker did not judge. The browser's gateway (DEC-7470) is to
//! call these in place of the connect sites that call them today.
//!
//! The shared HTTP/3 connection's UDP socket comes from the broker too
//! once the engine's `Http3Connection` takes a socket it did not make
//! (asked of the engine's session); until then it cannot start in a
//! confined fetcher, and its tabs use TCP (DEC-7502 item 11).
//!
//! This crate's own unit tests have no broker; they connect directly, with
//! the system's resolver, as the broker would.

use std::net::{SocketAddr, TcpStream};
use std::time::Instant;

use confine::broker::connect::Failed;
#[cfg(not(test))]
use confine::broker::connect::connector;

/// The broker's own deadline for one connection is the engine's connect
/// limit, which the fetcher's opening keeps too.
const _: () = assert!(
    confine::broker::connect::CONNECT_DEADLINE.as_micros() == neoteletext_web::consts::DEFAULT_CONNECT_TIMEOUT_US as u128,
    "the broker works on a connection as long as the fetcher waits for it"
);

/// A TCP connection to `host` and `port`, and the address it reached.
///
/// # Errors
/// When the broker refused it or did not answer by `until`.
pub(crate) fn tcp(host: &str, port: u16, until: Instant) -> Result<(TcpStream, SocketAddr), Failed> {
    #[cfg(not(test))]
    return connector()?.tcp(host, port, until);
    #[cfg(test)]
    direct::tcp(host, port, until)
}

/// A TCP connection to the proxy this process was started with, for
/// `host` and `port`, and the destination's checked address (DEC-637
/// version 4).
///
/// # Errors
/// As [`tcp`].
pub(crate) fn through_proxy(proxy: (&str, u16), host: &str, port: u16, until: Instant) -> Result<(TcpStream, SocketAddr), Failed> {
    #[cfg(not(test))]
    {
        let _ = proxy;
        connector()?.through_proxy(host, port, until)
    }
    #[cfg(test)]
    {
        // The tests' destinations are names no resolver knows, which the
        // proxy alone is asked for: the proxy's own address stands in.
        let _ = (host, port);
        direct::tcp(proxy.0, proxy.1, until)
    }
}

/// The broker's refusal of a local address or name, which the fetcher
/// reports as its own refusal of one.
pub(crate) fn refused_as_local(failed: &Failed) -> bool {
    use confine::broker::connect::Refusal;
    matches!(failed, Failed::Refused(Refusal::LocalRefused | Refusal::NotListed | Refusal::NeedsPermission | Refusal::LocalName))
}

/// The unit tests' sockets, made directly.
#[cfg(test)]
mod direct {
    use std::net::{SocketAddr, TcpStream, ToSocketAddrs as _};
    use std::time::Instant;

    use confine::broker::connect::{Failed, Refusal};

    /// Each address `host` resolves to, in turn, as the broker tries them.
    pub(super) fn tcp(host: &str, port: u16, until: Instant) -> Result<(TcpStream, SocketAddr), Failed> {
        let addresses = (host, port).to_socket_addrs().map_err(|_| Failed::Refused(Refusal::NoSuchName))?;
        for address in addresses {
            let wait = until.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                return Err(Failed::TimedOut);
            }
            if let Ok(socket) = TcpStream::connect_timeout(&address, wait) {
                return Ok((socket, address));
            }
        }
        Err(Failed::Refused(Refusal::Unreachable))
    }
}
