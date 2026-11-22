//! The rule the broker judges a network helper's connections by (DEC-7502
//! item 4 d), for the broker to use outside the helper: the browser's own
//! rule, called here, so the broker holds no copy of it. Until the engine's
//! one rule crate lands (DEC-7470 item 2, engine branch `localaccess`),
//! [`judge_address`] and [`judge_name`] are the one place to switch.

use std::net::IpAddr;
use std::sync::Arc;

use confine::broker::Program;
use confine::broker::connect::{Grant, Judge, Refusal, Verdict};
use protocol::web::AddressSpace;

use crate::arguments::arguments;
use crate::web::local::{Access, Asker, local_access, space_of};
use crate::web::policy::ChannelPolicy;

/// Who asks: the browser's own load of a channel's files, or a page's
/// scripts in a web client, with the page's place as the trusted core
/// started that client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Who {
    /// A channel's or a snapshot's files, or the updater's host: what the
    /// viewer asked for itself.
    Load,
    /// A page's requests.
    Page(Asker),
}

/// The rule for one helper.
#[derive(Debug)]
struct Rule {
    who: Who,
    /// The local addresses the browser was started allowing, from the
    /// broker's own command line, never from a helper or the core.
    allowed: Vec<IpAddr>,
}

/// What the rule says of `ip` for `who`, with `allowed` the local
/// addresses allowed (DEC-7466 item 1: none, nothing local at all).
#[must_use]
fn judge_address(who: Who, ip: IpAddr, allowed: &[IpAddr]) -> Verdict {
    let ip = ip.to_canonical();
    let local = space_of(ip) != AddressSpace::Public;
    if !local {
        return Verdict { refusal: None, local };
    }
    // DEC-7466 item 1: the gate, before any page rule.
    if !allowed.iter().any(|named| named.to_canonical() == ip) {
        return Verdict { refusal: Some(if allowed.is_empty() { Refusal::LocalRefused } else { Refusal::NotListed }), local };
    }
    let refusal = match who {
        Who::Load => None,
        // DEC-7315's page rules, as the web client applies them.
        Who::Page(asker) => match local_access(asker, ip, allowed) {
            Access::Allowed => None,
            Access::NeedsLocalNetwork | Access::NeedsThisDevice => Some(Refusal::NeedsPermission),
            Access::Refused => Some(Refusal::LocalRefused),
        },
    };
    Verdict { refusal, local }
}

/// Why `host` may not even be looked up: a local name while no local
/// address is allowed (DEC-7467 item 3), by the engine's list of local
/// names.
#[must_use]
fn judge_name(host: &str, allowed: &[IpAddr]) -> Option<Refusal> {
    (allowed.is_empty() && neoteletext_web::proxy::hidden_local(host)).then_some(Refusal::LocalName)
}

impl Judge for Rule {
    fn name(&self, host: &str) -> Option<Refusal> {
        judge_name(host, &self.allowed)
    }

    fn address(&self, ip: IpAddr) -> Verdict {
        judge_address(self.who, ip, &self.allowed)
    }
}

/// The grant of a helper of the fetcher program started with `given`, its
/// UDP port `udp_port`, with `allowed` the local addresses allowed: who it
/// is, its proxy and its port, read by the fetcher's own reader of its
/// arguments, so the broker judges exactly what the helper was told.
///
/// # Errors
/// When the arguments are not a fetcher's.
pub fn fetcher_grant(given: &[String], udp_port: Option<u16>, allowed: &[IpAddr]) -> Result<Grant, String> {
    let read = arguments(given.iter().cloned())?;
    let who = match read.web_client {
        Some(_) => {
            let policy = ChannelPolicy::new(&read.channel).ok_or_else(|| format!("{}: not a channel identity", read.channel))?;
            Who::Page(Asker { space: read.page_space, secure: policy.is_secure_context() })
        }
        None => Who::Load,
    };
    let proxy = read.proxy.map(|proxy| (proxy.host, proxy.port));
    Ok(Grant { judge: Arc::new(Rule { who, allowed: allowed.to_vec() }), proxy, udp_port, only: None })
}

/// The grant of the updater: its one host and port, through `proxy` if the
/// trusted core named one (`--proxy URL`), judged as a load of the
/// viewer's own (the update host is public; a local one is refused unless
/// allowed).
///
/// # Errors
/// When the arguments are not the updater's.
pub fn updater_grant(given: &[String], host: &str, port: u16, allowed: &[IpAddr]) -> Result<Grant, String> {
    let proxy = match given {
        [] => None,
        [flag, proxy] if flag == "--proxy" => {
            let proxy = neoteletext_web::proxy::Proxy::parse(proxy).map_err(|error| error.to_string())?;
            Some((proxy.host, proxy.port))
        }
        _ => return Err(String::from("the updater takes a proxy and nothing else")),
    };
    Ok(Grant { judge: Arc::new(Rule { who: Who::Load, allowed: allowed.to_vec() }), proxy, udp_port: None, only: Some((host.to_owned(), port)) })
}

/// The grant of `program` started with `given`, as the broker asks it
/// before the helper starts.
///
/// # Errors
/// When it is no program the broker connects for, or its arguments are
/// not its own.
pub fn grant(program: Program, given: &[String], udp_port: Option<u16>, allowed: &[IpAddr], update_host: (&str, u16)) -> Result<Grant, String> {
    match program {
        Program::Fetcher => fetcher_grant(given, udp_port, allowed),
        Program::Updater => updater_grant(given, update_host.0, update_host.1, allowed),
        other => Err(format!("the broker connects for no {}", other.name())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    /// DEC-7466 item 1, REQ-7489: without the flag nothing local is
    /// allowed, to a load or a page, and every local address is marked to
    /// be logged; with it, only the addresses it names; public addresses
    /// are allowed and not logged.
    #[test]
    fn the_broker_s_rule_gates_local_addresses_on_the_flag() {
        let page = Who::Page(Asker { space: AddressSpace::Public, secure: true });
        for who in [Who::Load, page] {
            for local in ["127.0.0.1", "::1", "192.168.1.10", "::ffff:10.0.0.1", "fe80::1"] {
                assert_eq!(judge_address(who, ip(local), &[]), Verdict { refusal: Some(Refusal::LocalRefused), local: true }, "{who:?} {local}");
                assert_eq!(judge_address(who, ip(local), &[ip("10.9.9.9")]).refusal, Some(Refusal::NotListed), "{who:?} {local}");
            }
            assert_eq!(judge_address(who, ip("8.8.8.8"), &[]), Verdict { refusal: None, local: false });
            assert_eq!(judge_address(who, ip("127.0.0.1"), &[ip("127.0.0.1")]), Verdict { refusal: None, local: true }, "{who:?}");
            assert_eq!(judge_address(who, ip("::ffff:127.0.0.1"), &[ip("127.0.0.1")]).refusal, None, "an IPv4 address written as IPv6 is itself");
        }
        assert_eq!(judge_name("printer.local", &[]), Some(Refusal::LocalName));
        assert_eq!(judge_name("localhost", &[]), Some(Refusal::LocalName));
        assert_eq!(judge_name("a.example", &[]), None);
        assert_eq!(judge_name("localhost", &[ip("127.0.0.1")]), None, "with local access on, a local name is looked up and its address judged");
    }

    /// DEC-7502 item 3: the grant is read from the helper's own arguments:
    /// a web client is a page of its space, a channel's fetcher a load, a
    /// proxy is the one given, and the updater reaches its own host alone.
    #[test]
    fn a_grant_is_read_from_what_the_helper_was_started_with() {
        let strings = |given: &[&str]| given.iter().map(|text| (*text).to_owned()).collect::<Vec<_>>();
        let fetcher = fetcher_grant(&strings(&["https://a.example/", "--proxy", "http://p.example:3128"]), None, &[]).unwrap();
        assert_eq!(fetcher.proxy, Some((String::from("p.example"), 3128)));
        let token = "00".repeat(protocol::web::PARTITION_TOKEN_BYTES);
        let client = fetcher_grant(&strings(&["https://a.example/", "--web-client", &token]), None, &[ip("127.0.0.1")]).unwrap();
        assert_eq!(client.judge.address(ip("8.8.8.8")).refusal, None);
        assert!(fetcher_grant(&strings(&["https://a.example/", "--bogus", "x"]), None, &[]).is_err());
        let updater = updater_grant(&[], "update.example", 443, &[]).unwrap();
        assert_eq!(updater.only, Some((String::from("update.example"), 443)));
        assert!(updater_grant(&strings(&["--other"]), "update.example", 443, &[]).is_err());
        assert!(grant(Program::Decoder, &[], None, &[], ("update.example", 443)).is_err());
    }
}
