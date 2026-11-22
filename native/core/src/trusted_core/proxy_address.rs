//! The proxy's address, resolved when the proxy is configured and when
//! the browser starts (DEC-637 version 4 item 3): the panel shows it
//! beside the proxy, and every process started after it is resolved is
//! given that address and port, which alone each reaches as the proxy, so
//! that what the viewer sees is what is reached. The name is resolved on
//! a thread of its own, since the system resolver blocks and cannot be
//! interrupted; the answer comes back as an event, and one for a proxy no
//! longer set is let go.

use std::net::{SocketAddr, ToSocketAddrs};

use neoteletext::settings::Proxy as StoredProxy;

use super::{Core, Event};

/// Where the configured proxy's name stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ProxyAddress {
    /// No proxy is set.
    None,
    /// The proxy of this address (its `url`) is being resolved.
    Resolving(String),
    /// The proxy of this address resolved to the address given.
    Resolved(String, SocketAddr),
    /// The proxy of this address did not resolve, and why.
    Failed(String, String),
}

/// The first address `host` and `port` resolve to: the core's one call to
/// the system resolver. An address written out is not looked up.
fn resolve(host: &str, port: u16) -> Result<SocketAddr, String> {
    #[expect(
        clippy::disallowed_methods,
        reason = "network: the trusted core resolves the proxy the viewer configured, to show and pin its address (DEC-637 version 4 item 3)"
    )]
    let answer = (host, port).to_socket_addrs();
    answer.map_err(|error| error.to_string())?.next().ok_or_else(|| format!("{host} has no address"))
}

/// The proxy's host and port.
fn host_and_port(proxy: &StoredProxy) -> (&str, u16) {
    match proxy {
        StoredProxy::Http { host, port } | StoredProxy::Socks5 { host, port } => (host, *port),
    }
}

impl Core {
    /// Resolves the configured proxy's name on a thread of its own, as the
    /// browser starts and whenever the proxy is changed.
    pub(super) fn resolve_proxy(&mut self) {
        let Some(proxy) = self.settings.proxy.clone() else {
            self.proxy_address = ProxyAddress::None;
            return;
        };
        let url = proxy.url();
        self.proxy_address = ProxyAddress::Resolving(url.clone());
        let events = self.events.clone();
        std::thread::spawn(move || {
            let (host, port) = host_and_port(&proxy);
            let _ = events.send(Event::ProxyResolved(url, resolve(host, port)));
        });
    }

    /// The answer for the proxy of `url`: kept, and the panel told, if
    /// that proxy is still the one set.
    pub(super) fn proxy_resolved(&mut self, url: String, answer: Result<SocketAddr, String>) -> Result<(), String> {
        if self.settings.proxy.as_ref().map(StoredProxy::url).as_ref() != Some(&url) {
            return Ok(());
        }
        self.proxy_address = match answer {
            Ok(address) => ProxyAddress::Resolved(url, address),
            Err(why) => {
                self.log(protocol::console::Level::Warning, None, &format!("the proxy {url} does not resolve: {why}"));
                ProxyAddress::Failed(url, why)
            }
        };
        self.send_settings()
    }

    /// The proxy every process started now is given, as `kind://host:port`:
    /// its resolved address in place of its name once that is known.
    pub(super) fn proxy_url(&self) -> Option<String> {
        let proxy = self.settings.proxy.as_ref()?;
        Some(match &self.proxy_address {
            ProxyAddress::Resolved(url, address) if *url == proxy.url() => proxy.at(*address).url(),
            _ => proxy.url(),
        })
    }

    /// Where a process started now may connect: the local access of the
    /// command line, and the proxy by its resolved address.
    pub(super) fn reach(&self) -> super::processes::Reach {
        super::processes::Reach::of(self.allow_local.as_ref(), &self.settings).proxied_by(self.proxy_url())
    }

    /// What the panel says beside the proxy.
    pub(super) fn proxy_address_view(&self) -> Option<String> {
        let current = self.settings.proxy.as_ref()?.url();
        Some(match &self.proxy_address {
            ProxyAddress::Resolved(url, address) if *url == current => address.to_string(),
            ProxyAddress::Failed(url, why) if *url == current => format!("does not resolve: {why}"),
            ProxyAddress::None | ProxyAddress::Resolving(_) | ProxyAddress::Resolved(..) | ProxyAddress::Failed(..) => String::from("resolving"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DEC-637 version 4 item 3: a proxy set is resolved and its address
    /// shown beside it, and processes started after are given the address
    /// in place of the name; an answer for a proxy no longer set is let
    /// go, and a name that does not resolve is said.
    #[test]
    fn the_proxy_is_resolved_shown_and_given_by_its_address() {
        let (mut core, _stand_in) = super::super::test_support::core_on("a.invalid");
        core.settings.proxy = StoredProxy::from_parts("http", "proxy.invalid", 3128);
        core.resolve_proxy();
        assert_eq!(core.proxy_address_view().as_deref(), Some("resolving"));
        assert_eq!(core.proxy_url().as_deref(), Some("http://proxy.invalid:3128"), "the name until it resolves");
        let address: SocketAddr = "203.0.113.9:3128".parse().unwrap();
        core.proxy_resolved(String::from("http://proxy.invalid:3128"), Ok(address)).unwrap();
        assert_eq!(core.proxy_address_view().as_deref(), Some("203.0.113.9:3128"));
        assert_eq!(core.proxy_url().as_deref(), Some("http://203.0.113.9:3128"));
        core.proxy_resolved(String::from("http://other.invalid:1"), Ok("198.51.100.1:1".parse().unwrap())).unwrap();
        assert_eq!(core.proxy_url().as_deref(), Some("http://203.0.113.9:3128"), "another proxy's answer is let go");
        core.settings.proxy = StoredProxy::from_parts("socks5", "other.invalid", 1080);
        core.resolve_proxy();
        core.proxy_resolved(String::from("socks5://other.invalid:1080"), Err(String::from("no such name"))).unwrap();
        assert_eq!(core.proxy_address_view().as_deref(), Some("does not resolve: no such name"));
        assert_eq!(core.proxy_url().as_deref(), Some("socks5://other.invalid:1080"));
        core.settings.proxy = None;
        core.resolve_proxy();
        assert_eq!((core.proxy_address_view(), core.proxy_url()), (None, None));
    }

    /// An address written out resolves to itself, with no lookup.
    #[test]
    fn an_address_written_out_is_its_own_answer() {
        assert_eq!(resolve("127.0.0.1", 8080), Ok("127.0.0.1:8080".parse().unwrap()));
    }
}
