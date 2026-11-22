//! Requests to this computer and the local network: the one rule, used
//! by both of the fetcher's paths, a channel fetcher's own fetch of a
//! channel's files and the web client's requests for scripts (the
//! browser's DEC-7466, on neoteletext-common's DEC-7315).
//!
//! Each address is of one of three address spaces. Without the flag
//! `--allow-local-ips` nothing reaches this computer or the local
//! network, whoever asks. With it, an address its list does not name is
//! refused as well; one it names is then judged by DEC-7315's rules: a
//! page loaded from the internet needs the viewer's permission to ask
//! this computer or the local network, which until the browser can ask
//! for it is being refused, and the browser's own fetch of a channel's
//! files is not judged by them, as a top-level navigation is not
//! (TODO-7316 item 12).
//!
//! The decision is made on the address a name resolved to, and again on
//! the address a connection reached, so a name that is given a public
//! address and then a local one gains nothing.

use std::net::IpAddr;

pub(crate) use neoteletext_local_access::{Access, Asker, HostCheck, NameRefusal};
use protocol::local_access::{LocalAccess, space_of as rule_space_of};
use protocol::web::{AddressSpace, Reason};

/// The address space of `ip` by the one rule (REQ-7479): embedded IPv4
/// unwrapped, and the engine's wider ranges local.
pub(crate) fn space_of(ip: IpAddr) -> AddressSpace {
    rule_space_of(ip)
}

/// The one rule's word for a page of the space `space`, secure or not.
pub(crate) const fn asker(space: AddressSpace, secure: bool) -> Asker {
    let space = match space {
        AddressSpace::Public => neoteletext_local_access::AddressSpace::Public,
        AddressSpace::Local => neoteletext_local_access::AddressSpace::Local,
        AddressSpace::Loopback => neoteletext_local_access::AddressSpace::Loopback,
    };
    Asker { space, secure }
}

/// The failure a request given `access` ends with, if it may not be made.
pub(crate) const fn failure(access: Access) -> Option<Reason> {
    match access {
        Access::Public | Access::Allowed => None,
        Access::NoFlag => Some(Reason::LocalOff),
        Access::NotListed => Some(Reason::LocalNotListed),
        Access::NeedsLocalNetwork => Some(Reason::LocalPermission),
        Access::NeedsThisDevice => Some(Reason::DevicePermission),
        Access::Refused => Some(Reason::LocalRefused),
    }
}

/// What `host` is before any lookup, by the one rule
/// (`neoteletext_local_access::judge_host`, REQ-7478), under the local
/// access `flag`: the one place both of the fetcher's paths ask it.
pub(crate) fn judge_host(host: &str, flag: Option<&LocalAccess>) -> HostCheck {
    neoteletext_local_access::judge_host(host, flag.map(LocalAccess::list))
}

/// The one decision (the engine's `neoteletext_local_access::decide`,
/// REQ-7475): whether `target` may be reached, by the page `asker` or,
/// with none, by the browser's own fetch of a channel's files, when the
/// browser was started with the local access `flag`. A request to the
/// page's own origin is judged as any other, stricter than the behaviour
/// followed, so that a name pointed at the local network after its page
/// was loaded is not that page's to ask.
pub(crate) fn local_access(flag: Option<&LocalAccess>, asker: Option<Asker>, target: IpAddr) -> Access {
    neoteletext_local_access::decide(flag.map(LocalAccess::list), asker, target)
}

/// Whether an address is known to be of the local network before its
/// name is resolved (the Local Network Access draft, sections 2.5 and
/// 3.2; TODO-7316 item 10): the script declared it so
/// (`targetAddressSpace: "local"`), its host is an address of the local
/// network written out, or its host's name ends in `.local`. Such a
/// request is not mixed content from a page loaded securely; the rule on
/// the local network still decides whether it is made.
pub(crate) fn known_local(url: &url::Url, declared: Option<AddressSpace>) -> bool {
    /// The top-level name of multicast DNS (RFC 6762 section 3).
    const LOCAL_NAME: &str = "local";
    declared == Some(AddressSpace::Local)
        || match url.host() {
            Some(url::Host::Ipv4(address)) => space_of(IpAddr::V4(address)) == AddressSpace::Local,
            Some(url::Host::Ipv6(address)) => space_of(IpAddr::V6(address)) == AddressSpace::Local,
            Some(url::Host::Domain(name)) => {
                let name = name.strip_suffix('.').unwrap_or(name);
                name.rsplit('.').next().is_some_and(|last| last.eq_ignore_ascii_case(LOCAL_NAME)) && name.contains('.')
            }
            None => false,
        }
}

/// Whether an answer's address is where the script said the address
/// would be (`targetAddressSpace`; TODO-7316 item 10, "wrong
/// declaration"). `peer` is the address connected to, none through a
/// proxy, where the server's address is not known and is taken as
/// public, as the behaviour followed takes it.
pub(crate) fn is_as_declared(peer: Option<IpAddr>, declared: Option<AddressSpace>) -> bool {
    declared.is_none_or(|declared| peer.map_or(AddressSpace::Public, space_of) == declared)
}

#[cfg(test)]
mod tests {
    use super::*;
    use neoteletext_transport::web_address;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    /// TODO-7316 item 10: what is known to be local before a name is
    /// resolved, and whether an answer came from where the script said.
    #[test]
    fn a_declared_or_written_local_address_is_known_and_a_wrong_declaration_is_seen() {
        let host = |text: &str| url::Url::parse(text).unwrap();
        for (address, known) in [
            ("http://192.168.1.10/", true),
            ("http://10.0.0.1:8080/", true),
            ("http://[fe80::1]/", true),
            ("http://printer.local/", true),
            ("http://printer.LOCAL./", true),
            ("http://local/", false),
            ("http://notlocal/", false),
            ("http://printer.localhost.example/", false),
            ("http://127.0.0.1/", false),
            ("http://93.184.216.34/", false),
            ("http://device.example/", false),
        ] {
            assert_eq!(known_local(&host(address), None), known, "{address}");
        }
        assert!(known_local(&host("http://device.example/"), Some(AddressSpace::Local)));
        assert!(!known_local(&host("http://device.example/"), Some(AddressSpace::Loopback)), "this computer by name is asked over https or as localhost");
        assert!(!known_local(&host("http://device.example/"), Some(AddressSpace::Public)));
        for (peer, declared, holds) in [
            (Some("192.168.1.10"), None, true),
            (Some("192.168.1.10"), Some(AddressSpace::Local), true),
            (Some("192.168.1.10"), Some(AddressSpace::Public), false),
            (Some("127.0.0.1"), Some(AddressSpace::Local), false),
            (Some("127.0.0.1"), Some(AddressSpace::Loopback), true),
            (Some("93.184.216.34"), Some(AddressSpace::Local), false),
            (None, Some(AddressSpace::Public), true),
            (None, Some(AddressSpace::Local), false),
            (None, None, true),
        ] {
            assert_eq!(is_as_declared(peer.map(ip), declared), holds, "{peer:?} {declared:?}");
        }
    }

    /// TODO-7316 item 5: the ranges of each space, as verified, and the
    /// engine's wider list kept where it is stricter.
    #[test]
    fn each_address_is_of_one_space() {
        for address in ["127.0.0.1", "127.255.255.254", "::1", "0.0.0.0", "::", "::ffff:127.0.0.1"] {
            assert_eq!(space_of(ip(address)), AddressSpace::Loopback, "{address}");
        }
        for address in [
            "10.0.0.1",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "100.127.255.255",
            "0.0.0.1",
            "0.255.255.255",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "febf::1",
            "fec0::1",
            "feff::1",
            "2001:db8::1",
            "3fff::1",
            "3fff:fff::1",
            "::ffff:192.168.1.1",
        ] {
            assert_eq!(space_of(ip(address)), AddressSpace::Local, "{address}");
        }
        for address in [
            "8.8.8.8",
            "1.0.0.1",
            "172.32.0.1",
            "100.128.0.1",
            "100.63.255.255",
            "192.167.1.1",
            "2606:4700::1111",
            "2001:db9::1",
            "3ffe::1",
            "3fff:1000::1",
            "4000::1",
            "fbff::1",
            "::ffff:8.8.8.8",
        ] {
            assert_eq!(space_of(ip(address)), AddressSpace::Public, "{address}");
        }
        // The engine's wider list: nothing it blocks is public here.
        for address in ["224.0.0.1", "255.255.255.255", "192.0.0.1", "198.18.0.1", "ff02::1"] {
            let address = ip(address);
            assert!(web_address(address).is_blocked(), "{address} is on the engine's list");
            assert_eq!(space_of(address), AddressSpace::Local, "{address}");
        }
    }

    /// DEC-7466 with TODO-7316 item 7: without the flag nothing local is
    /// reached, whoever asks; with it, what its list does not name is
    /// refused too; what it names, a page from this computer or the local
    /// network asks freely, a page from the internet only with the
    /// viewer's permission, one for each, and not at all unless it is a
    /// secure context; and the browser's own fetch of a channel's files
    /// is not judged by the page rules. A public address is always
    /// reached.
    #[test]
    fn nothing_local_is_reached_without_the_flag_and_what_it_names_follows_the_page_rules() {
        use Access::{Allowed, NeedsLocalNetwork, NeedsThisDevice, NoFlag as Off, NotListed, Public as Open, Refused};
        use AddressSpace::{Local, Loopback, Public};
        let (loopback, local, public) = (ip("127.0.0.1"), ip("192.168.1.10"), ip("8.8.8.8"));
        let all = LocalAccess::parse(["all"]).unwrap();
        for (space, secure, target, access) in [
            (Public, true, public, Open),
            (Public, true, local, NeedsLocalNetwork),
            (Public, true, loopback, NeedsThisDevice),
            (Public, false, public, Open),
            (Public, false, local, Refused),
            (Public, false, loopback, Refused),
            (Local, false, public, Open),
            (Local, false, local, Allowed),
            (Local, false, loopback, Allowed),
            (Loopback, true, public, Open),
            (Loopback, true, local, Allowed),
            (Loopback, true, loopback, Allowed),
        ] {
            let asker = Some(asker(space, secure));
            assert_eq!(local_access(Some(&all), asker, target), access, "{space:?}, secure {secure}, to {target}");
            let without = if target == public { Open } else { Off };
            assert_eq!(local_access(None, asker, target), without, "no flag: {space:?}, secure {secure}, to {target}");
        }
        // The browser's own fetch: by the flag alone.
        assert_eq!((local_access(None, None, loopback), local_access(None, None, local), local_access(None, None, public)), (Off, Off, Open));
        assert_eq!((local_access(Some(&all), None, loopback), local_access(Some(&all), None, local)), (Allowed, Allowed));
        // A list: what it names, in any spelling, and nothing else.
        let named = LocalAccess::parse(["192.168.1.10"]).unwrap();
        let home = Some(asker(Loopback, true));
        assert_eq!(local_access(Some(&named), home, ip("::ffff:192.168.1.10")), Allowed);
        assert_eq!(local_access(Some(&named), home, ip("192.168.1.11")), NotListed);
        assert_eq!(local_access(Some(&named), home, loopback), NotListed);
        assert_eq!(local_access(Some(&named), None, local), Allowed);
        assert_eq!(local_access(Some(&named), None, loopback), NotListed);
        // Named, it is not taken as public: a public page still needs
        // the viewer's permission (DEC-7466 version 4, point 1).
        assert_eq!(local_access(Some(&named), Some(asker(Public, true)), local), NeedsLocalNetwork);
        assert_eq!(local_access(Some(&named), Some(asker(Public, false)), local), Refused);
        // The engine's wider ranges are local here, and so refused
        // without the flag.
        assert_eq!(local_access(None, None, ip("224.0.0.1")), Off);
        assert_eq!(
            (failure(Allowed), failure(Off), failure(NotListed), failure(NeedsLocalNetwork), failure(NeedsThisDevice), failure(Refused)),
            (
                None,
                Some(Reason::LocalOff),
                Some(Reason::LocalNotListed),
                Some(Reason::LocalPermission),
                Some(Reason::DevicePermission),
                Some(Reason::LocalRefused)
            )
        );
    }
}
