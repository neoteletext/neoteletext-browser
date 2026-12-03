//! The proxy's address, resolved when the proxy is configured and when
//! the browser starts (DEC-637 version 4 item 3): the panel shows it
//! beside the proxy, and every process started after it is resolved is
//! given that address and port, which alone each reaches as the proxy, so
//! that what the viewer sees is what is reached. The core is confined
//! with no network (DEC-7469), so the broker resolves the name, by the one
//! resolution its own proxy connections use, and the address shown is the
//! first the broker connects as the proxy. It is asked on a thread of its
//! own, since the broker answers only once the system resolver has; the
//! answer comes back as an event, and one for a proxy no longer set is
//! let go.

use std::net::SocketAddr;
use std::sync::Arc;

use confine::broker::Broker;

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

/// The address the broker resolved the proxy at `host` and `port` to. A
/// core with no broker, a test's, has no way to resolve it.
fn resolve(broker: Option<&Arc<Broker>>, host: &str, port: u16) -> Result<SocketAddr, String> {
    broker.ok_or("no broker to resolve it")?.look_up_proxy(host, port)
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
        let broker = self.broker.clone();
        std::thread::spawn(move || {
            let (host, port) = host_and_port(&proxy);
            let _ = events.send(Event::ProxyResolved(url, resolve(broker.as_ref(), host, port)));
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

#[cfg(all(test, unix))]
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

    /// TODO-7529 item 4: the confined core has no network (DEC-7469), so
    /// it asks the broker, and the panel shows the address the broker
    /// resolved, which the broker's proxy connections reach first; a name
    /// the broker cannot resolve is said not to resolve. Before, the core
    /// called the system resolver itself, which its sandbox refuses, and
    /// a proxy given by name was shown as not resolving while connections
    /// through it worked.
    #[test]
    fn the_proxy_is_resolved_by_the_broker_and_shown() {
        /// Far longer than the stand-in takes to answer.
        const ANSWERED_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);
        let (mut core, stand_in) = super::super::test_support::core_on("a.invalid");
        let (events, incoming) = std::sync::mpsc::channel();
        core.events = events;
        let answered = |core: &mut Core| match incoming.recv_timeout(ANSWERED_WITHIN).unwrap() {
            Event::ProxyResolved(url, answer) => core.proxy_resolved(url, answer).unwrap(),
            _ => panic!("another event than the proxy's answer"),
        };
        let _ = stand_in.take_requests();
        stand_in.resolves("proxy.example", 3128, "203.0.113.9:3128".parse().unwrap());
        core.settings.proxy = StoredProxy::from_parts("http", "proxy.example", 3128);
        core.resolve_proxy();
        answered(&mut core);
        assert_eq!(core.proxy_address_view().as_deref(), Some("203.0.113.9:3128"));
        assert_eq!(core.proxy_url().as_deref(), Some("http://203.0.113.9:3128"));
        assert_eq!(
            stand_in.take_requests(),
            [confine::broker::Request::LookUpProxy { host: String::from("proxy.example"), port: 3128 }],
            "the broker was asked"
        );
        core.settings.proxy = StoredProxy::from_parts("socks5", "nowhere.example", 1080);
        core.resolve_proxy();
        answered(&mut core);
        assert_eq!(core.proxy_address_view().as_deref(), Some("does not resolve: nowhere.example has no address"));
        assert_eq!(core.proxy_url().as_deref(), Some("socks5://nowhere.example:1080"), "the name, which the broker resolves itself");
    }
}
