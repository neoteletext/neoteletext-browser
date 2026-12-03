//! The rule the broker judges a network helper's connections by (DEC-7502
//! item 4 d), for the broker to use outside the helper: the browser's own
//! rule, called here, so the broker holds no copy of it. Until the engine's
//! one rule crate lands (DEC-7470 item 2, engine branch `localaccess`),
//! [`crate::local_access::decide`] and [`crate::local_access::judge_host`]
//! are the one place to switch.
//!
//! It is in this crate, with the fetcher's reader of its arguments
//! ([`crate::fetcher::arguments`]), so that the broker's program links
//! neither the fetcher's library nor anything of its network stack
//! (DEC-2355; finding P01-1 of the review of 3 December 2026, TODO-7598).
//! What the broker runs over the trusted core's argument strings is
//! therefore exactly this module and that reader: the engine's proxy
//! reader, the one rule's list reader, and the engine's reader of a
//! channel's address ([`channel_is_secure`]). No general URL parser is
//! among them.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;

use confine::broker::Program;
use confine::broker::connect::{Grant, Judge, Refusal, Verdict};
use neoteletext_web::url::{Host, Scheme, Url};

use crate::fetcher::arguments::arguments;
use crate::local_access::{Access, Asker, HostCheck, LocalAccess, NameRefusal, asker, decide, judge_host};

/// Whether the channel identity written `channel` is a secure context (the
/// W3C Secure Contexts section 3.1), as the web client started with it
/// holds its pages to be: loaded over `https`, from this computer by name
/// or address, or from disk ([`crate::web::FILE_PAGE_IDENTITY`]). `None`
/// when the text is no channel identity: not an `http` or `https` address
/// of a folder, ending in `/`, with no user name, query or fragment.
///
/// The address is read by the engine's own reader
/// (`neoteletext_web::url::Url::parse`, its REQ-WEB-016), which the web
/// client also holds every channel's folder to, and which refuses what a
/// general URL parser would repair: a backslash, a byte outside ASCII, a
/// user name, an IPv4 address not in strict dotted decimal. So the broker
/// refuses to start a web client for any identity the web client would
/// read differently; the fetcher's tests hold the two readings equal.
#[must_use]
pub fn channel_is_secure(channel: &str) -> Option<bool> {
    /// The name of this computer, and the suffix of the names under it
    /// (RFC 6761 section 6.3).
    const LOCALHOST: &str = "localhost";
    /// See [`LOCALHOST`].
    const UNDER_LOCALHOST: &str = ".localhost";
    if channel == crate::web::FILE_PAGE_IDENTITY {
        return Some(true);
    }
    let folder = Url::parse(channel).ok()?;
    let is_folder =
        matches!(folder.scheme(), Scheme::Http | Scheme::Https) && folder.path().ends_with('/') && folder.query().is_none() && folder.fragment().is_none();
    if !is_folder {
        return None;
    }
    let loopback = match folder.host() {
        Host::Name(name) => name == LOCALHOST || name.ends_with(UNDER_LOCALHOST),
        Host::Ipv4(octets) => Ipv4Addr::from(octets).is_loopback(),
        Host::Ipv6(groups) => Ipv6Addr::from(groups).is_loopback(),
    };
    Some(folder.scheme() == Scheme::Https || loopback)
}

/// The rule for one helper: the page asking, or none for the browser's own
/// fetch of a channel's or page's files (or the updater's host), and the
/// local access the broker itself was started with, never a helper's or
/// the core's word for it.
#[derive(Debug)]
struct Rule {
    asker: Option<Asker>,
    access: Option<LocalAccess>,
}

/// The broker's refusal for the one rule's `access`, if it refuses.
const fn refusal(access: Access) -> Option<Refusal> {
    match access {
        Access::Public | Access::Allowed => None,
        Access::NoFlag | Access::Refused => Some(Refusal::LocalRefused),
        Access::NotListed => Some(Refusal::NotListed),
        Access::NeedsLocalNetwork | Access::NeedsThisDevice => Some(Refusal::NeedsPermission),
    }
}

impl Judge for Rule {
    fn name(&self, host: &str) -> Option<Refusal> {
        match judge_host(host, self.access.as_ref()) {
            HostCheck::Refused(NameRefusal::Local) => Some(Refusal::LocalName),
            // A numeric name the system would read as an address, or no
            // DNS name at all: never given to the resolver.
            HostCheck::Refused(_) => Some(Refusal::NoSuchName),
            HostCheck::Address(_) | HostCheck::Resolve => None,
        }
    }

    fn address(&self, ip: IpAddr) -> Verdict {
        let access = decide(self.access.as_ref(), self.asker, ip);
        Verdict { refusal: refusal(access), local: access.is_local_request() }
    }
}

/// The grant of a helper of the fetcher program started with `given`, its
/// UDP port `udp_port`, with `access` the local access the broker was
/// started with: who it is and its proxy, read by the fetcher's own reader
/// of its arguments, so the broker judges exactly what the helper was told.
///
/// # Errors
/// When the arguments are not a fetcher's.
pub fn fetcher_grant(given: &[String], udp_port: Option<u16>, access: Option<&LocalAccess>) -> Result<Grant, String> {
    let read = arguments(given.iter().cloned())?;
    let page = match read.web_client {
        Some(_) => {
            let secure = channel_is_secure(&read.channel).ok_or_else(|| format!("{}: not a channel identity", read.channel))?;
            Some(asker(read.page_space, secure))
        }
        None => None,
    };
    let proxy = read.proxy.map(|proxy| (proxy.host, proxy.port));
    Ok(Grant { judge: Arc::new(Rule { asker: page, access: access.cloned() }), proxy, udp_port, only: None })
}

/// The grant of a helper that fetches only its own pinned host: the
/// updater, through `proxy` if the trusted core named one (`--proxy URL`),
/// judged as the browser's own fetch.
///
/// # Errors
/// When the arguments are not the updater's.
pub fn updater_grant(given: &[String], host: &str, port: u16, access: Option<&LocalAccess>) -> Result<Grant, String> {
    let proxy = match given {
        [] => None,
        [flag, proxy] if flag == "--proxy" => {
            let proxy = neoteletext_web::proxy::Proxy::parse(proxy).map_err(|error| error.to_string())?;
            Some((proxy.host, proxy.port))
        }
        _ => return Err(String::from("the updater takes a proxy and nothing else")),
    };
    Ok(Grant { judge: Arc::new(Rule { asker: None, access: access.cloned() }), proxy, udp_port: None, only: Some((host.to_owned(), port)) })
}

/// The grant of the phone keyboard started with `given`: its relay, at
/// any host the relay names, judged as the browser's own fetch, through
/// its proxy if one was given; and the local access the broker was started
/// with only when the trusted core gave the keyboard the flag, which it
/// does for a test's own relay alone (decision 100, DEC-7466).
///
/// # Errors
/// When the arguments name a proxy that is not one.
pub fn keyboard_grant(given: &[String], access: Option<&LocalAccess>) -> Result<Grant, String> {
    let mut proxy = None;
    let mut local = false;
    let mut arguments = given.iter();
    while let Some(argument) = arguments.next() {
        if argument == "--proxy" {
            let value = arguments.next().ok_or("--proxy needs a value")?;
            let parsed = neoteletext_web::proxy::Proxy::parse(value).map_err(|error| error.to_string())?;
            proxy = Some((parsed.host, parsed.port));
        } else if argument.starts_with(crate::local_access::FLAG) {
            local = true;
        }
    }
    let access = access.filter(|_| local).cloned();
    Ok(Grant { judge: Arc::new(Rule { asker: None, access }), proxy, udp_port: None, only: None })
}

/// The grant of `program` started with `given`, as the broker asks it
/// before the helper starts.
///
/// # Errors
/// When it is no program the broker connects for, or its arguments are
/// not its own.
pub fn grant(program: Program, given: &[String], udp_port: Option<u16>, access: Option<&LocalAccess>, update_host: (&str, u16)) -> Result<Grant, String> {
    match program {
        Program::Fetcher => fetcher_grant(given, udp_port, access),
        Program::Updater => updater_grant(given, update_host.0, update_host.1, access),
        Program::Keyboard => keyboard_grant(given, access),
        other => Err(format!("the broker connects for no {}", other.name())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::AddressSpace;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    /// DEC-7466 item 1, REQ-7489: without the flag nothing local is
    /// allowed, to a load or a page, and every local address is marked to
    /// be logged; with it, only the addresses it names; public addresses
    /// are allowed and not logged.
    #[test]
    fn the_broker_s_rule_gates_local_addresses_on_the_flag() {
        let listed = LocalAccess::parse(["10.9.9.9"]).unwrap();
        let here = LocalAccess::parse(["127.0.0.1"]).unwrap();
        for page in [None, Some(asker(AddressSpace::Local, false))] {
            let rule = |access: Option<&LocalAccess>| Rule { asker: page, access: access.cloned() };
            for local in ["127.0.0.1", "::1", "192.168.1.10", "::ffff:10.0.0.1", "fe80::1"] {
                assert_eq!(rule(None).address(ip(local)), Verdict { refusal: Some(Refusal::LocalRefused), local: true }, "{page:?} {local}");
                assert_eq!(rule(Some(&listed)).address(ip(local)).refusal, Some(Refusal::NotListed), "{page:?} {local}");
            }
            assert_eq!(rule(None).address(ip("8.8.8.8")), Verdict { refusal: None, local: false });
            assert_eq!(rule(Some(&here)).address(ip("127.0.0.1")), Verdict { refusal: None, local: true }, "{page:?}");
            assert_eq!(rule(Some(&here)).address(ip("::ffff:127.0.0.1")).refusal, None, "an IPv4 address written as IPv6 is itself");
        }
        let public_page = Rule { asker: Some(asker(AddressSpace::Public, true)), access: Some(here.clone()) };
        assert_eq!(public_page.address(ip("127.0.0.1")).refusal, Some(Refusal::NeedsPermission), "the page rules after the gate");
        let off = Rule { asker: None, access: None };
        assert_eq!(off.name("printer.local"), Some(Refusal::LocalName));
        assert_eq!(off.name("localhost"), Some(Refusal::LocalName));
        assert_eq!(off.name("a.example"), None);
        assert_eq!(Rule { asker: None, access: Some(here) }.name("localhost"), None, "with local access on, a local name is looked up and its address judged");
    }

    /// DEC-7502 item 3: the grant is read from the helper's own arguments:
    /// a web client is a page of its space, a channel's fetcher a load, a
    /// proxy is the one given, and the updater reaches its own host alone.
    #[test]
    fn a_grant_is_read_from_what_the_helper_was_started_with() {
        let strings = |given: &[&str]| given.iter().map(|text| (*text).to_owned()).collect::<Vec<_>>();
        let fetcher = fetcher_grant(&strings(&["https://a.example/", "--proxy", "http://p.example:3128"]), None, None).unwrap();
        assert_eq!(fetcher.proxy, Some((String::from("p.example"), 3128)));
        let token = "00".repeat(crate::web::PARTITION_TOKEN_BYTES);
        let client = fetcher_grant(&strings(&["https://a.example/", "--web-client", &token]), None, None).unwrap();
        assert_eq!(client.judge.address(ip("8.8.8.8")).refusal, None);
        assert!(fetcher_grant(&strings(&["https://a.example/", "--bogus", "x"]), None, None).is_err());
        let updater = updater_grant(&[], "update.example", 443, None).unwrap();
        assert_eq!(updater.only, Some((String::from("update.example"), 443)));
        assert!(updater_grant(&strings(&["--other"]), "update.example", 443, None).is_err());
        assert_eq!(
            keyboard_grant(&strings(&["relay.example", "--proxy", "http://p.example:3128"]), None).unwrap().proxy,
            Some((String::from("p.example"), 3128))
        );
        assert!(grant(Program::Decoder, &[], None, None, ("update.example", 443)).is_err());
    }

    /// DEC-7502 item 3 with TODO-7598: the broker reads a web client's
    /// channel identity with the engine's reader alone. Only a folder's
    /// `http` or `https` address is one; it is a secure context over
    /// `https`, from this computer by name or address, or from disk; and
    /// what a general URL parser would repair into an address is refused,
    /// so no web client is started for an identity read two ways.
    #[test]
    fn a_channel_identity_is_read_by_the_engine_s_reader_alone() {
        for (identity, secure) in [
            ("https://host.example/home/", true),
            ("https://host.example/", true),
            ("http://host.example/home/", false),
            ("http://localhost:8080/a/", true),
            ("http://sub.localhost/a/", true),
            ("http://127.0.0.1/a/", true),
            ("http://[::1]:8080/a/", true),
            ("http://notlocalhost/a/", false),
            ("http://192.168.1.10/a/", false),
            (crate::web::FILE_PAGE_IDENTITY, true),
        ] {
            assert_eq!(channel_is_secure(identity), Some(secure), "{identity}");
        }
        for identity in [
            "",
            "https://host.example/home",
            "ftp://host.example/home/",
            "ws://host.example/home/",
            "wss://host.example/home/",
            "https://user@host.example/home/",
            "https://host.example/home/?q",
            "https://host.example/home/#f",
            "https:\\\\host.example\\home/",
            "http://0x7f.1/a/",
            "http://2130706433/a/",
            "https://h\u{f6}st.example/home/",
            "data:text/plain,/",
            "file:///home/",
            "home/",
        ] {
            assert_eq!(channel_is_secure(identity), None, "{identity}");
        }
        let strings = |given: &[&str]| given.iter().map(|text| (*text).to_owned()).collect::<Vec<_>>();
        let token = "00".repeat(crate::web::PARTITION_TOKEN_BYTES);
        assert!(fetcher_grant(&strings(&["http://0x7f.1/a/", "--web-client", &token]), None, None).is_err(), "no web client for what is no identity");
    }
}
