//! The flag's list as DEC-7466 item 2 (version 4) reads it: every form,
//! every refusal, and what each allows.

use std::net::IpAddr;

use super::{ENGINE_ADDRESSES, FLAG, Item, LocalAccess, Summary, listed_space};
use crate::web::AddressSpace;

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

fn read(values: &[&str]) -> Result<LocalAccess, String> {
    LocalAccess::parse(values.iter().copied())
}

/// Each form is read as its item, the uses of the flag add up, a repeat
/// is one item, and `all` among others is all.
#[test]
fn every_form_is_read() {
    let list = read(&["all"]).unwrap();
    assert_eq!(list.items(), [Item::All]);
    let list = read(&["localhost,192.168.1.10", "fd00::5,192.168.1.0/24", "fd00::/64,10.0.0.0/8,192.168.1.10"]).unwrap();
    assert_eq!(
        list.items(),
        [
            Item::Localhost,
            Item::Address(ip("192.168.1.10")),
            Item::Address(ip("fd00::5")),
            Item::Range(ip("192.168.1.0"), 24),
            Item::Range(ip("fd00::"), 64),
            Item::Range(ip("10.0.0.0"), 8),
        ]
    );
    assert_eq!(read(&["10.0.0.1,all", "localhost"]).unwrap().items(), [Item::All], "all with others is all");
}

/// What a refusal names: the item, and the forms allowed.
fn refused(value: &str, why: &str) {
    let message = read(&[value]).unwrap_err();
    assert!(message.starts_with(FLAG) && message.contains(why) && message.contains("`all`, `localhost`"), "{value}: {message}");
}

/// A name, a port, an empty item, anything else, and a public address,
/// are each refused with a message naming the item.
#[test]
fn what_is_no_item_is_refused_naming_it() {
    for (value, why) in [
        ("", "an empty item"),
        ("10.0.0.1,", "an empty item"),
        (",10.0.0.1", "an empty item"),
        ("nas.lan", "`nas.lan` is not an item"),
        ("ALL", "`ALL` is not an item"),
        ("Localhost", "`Localhost` is not an item"),
        ("192.168.1.10:8080", "`192.168.1.10:8080` is not an item"),
        ("[::1]", "`[::1]` is not an item"),
        ("[::1]:80", "is not an item"),
        (" 10.0.0.1", "is not an item"),
        ("10.0.0.1-10.0.0.9", "is not an item"),
        ("8.8.8.8", "`8.8.8.8` is a public address"),
        ("2606:4700::1111", "is a public address"),
        ("::ffff:10.0.0.1", "write it as IPv4"),
    ] {
        refused(value, why);
    }
    let long = "1".repeat(super::MAX_ITEM_TEXT + 1);
    refused(&long, "too long");
    let many: Vec<String> = (0..=super::MAX_ITEMS).map(|n| format!("10.0.{}.{}", n / 256, n % 256)).collect();
    assert!(read(&[&many.join(",")]).unwrap_err().contains("more than"));
}

/// A range's prefix length is of its family, its address is its
/// network's (the message names the one to write), and it holds nothing
/// public.
#[test]
fn a_range_is_refused_unless_it_is_a_network_of_local_addresses() {
    for (value, why) in [
        ("192.168.1.5/24", "write 192.168.1.0/24"),
        ("10.1.0.0/8", "write 10.0.0.0/8"),
        ("fd00::5/64", "write fd00::/64"),
        ("fe80::1/10", "write fe80::/10"),
        ("10.0.0.0/33", "no prefix length of 0 to 32"),
        ("fd00::/129", "no prefix length of 0 to 128"),
        ("10.0.0.0/", "no prefix length"),
        ("10.0.0.0/+8", "no prefix length"),
        ("10.0.0.0/x", "no prefix length"),
        ("nas.lan/24", "its address is not an IP address"),
        ("0.0.0.0/0", "includes public addresses"),
        ("::/0", "includes public addresses"),
        ("8.8.8.0/24", "includes public addresses"),
        ("172.0.0.0/8", "includes public addresses"),
        ("192.168.0.0/15", "includes public addresses"),
        ("fc00::/6", "includes public addresses"),
        ("126.0.0.0/7", "includes public addresses"),
        ("127.0.0.0/7", "write 126.0.0.0/7"),
        ("::/126", "includes public addresses"),
        ("::ffff:10.0.0.0/104", "write it as IPv4"),
    ] {
        refused(value, why);
    }
    // Blocks that meet make one range: `::` and `::1`, and the two IPv6
    // blocks after fe80::.
    for value in ["::/127", "fe80::/9", "0.0.0.0/8", "127.0.0.0/8", "10.0.0.0/8", "fc00::/7", "3fff::/20", "2001:db8::/32", "192.168.7.7/32"] {
        assert!(read(&[value]).is_ok(), "{value}: {:?}", read(&[value]));
    }
}

/// A range allows its first and last addresses and nothing one past
/// either, in each family.
#[test]
fn a_range_allows_from_its_first_address_to_its_last() {
    let list = read(&["192.168.1.0/24,fd00::/64"]).unwrap();
    for address in ["192.168.1.0", "192.168.1.255", "fd00::", "fd00::ffff:ffff:ffff:ffff"] {
        assert!(list.allows(ip(address)), "{address}");
    }
    for address in ["192.168.0.255", "192.168.2.0", "fcff:ffff:ffff:ffff:ffff:ffff:ffff:ffff", "fd00:0:0:1::", "10.0.0.1", "127.0.0.1"] {
        assert!(!list.allows(ip(address)), "{address}");
    }
    // An address written as IPv6 is judged as the IPv4 address.
    assert!(list.allows(ip("::ffff:192.168.1.9")));
}

/// `localhost` is the loopback space; a range overlapping it allows what
/// it holds, and the two together what either does.
#[test]
fn localhost_is_this_computer_and_a_range_over_it_adds_to_it() {
    let localhost = read(&["localhost"]).unwrap();
    for address in ["127.0.0.1", "127.255.255.255", "::1", "0.0.0.0", "::", "::ffff:127.0.0.1"] {
        assert!(localhost.allows(ip(address)), "{address}");
    }
    for address in ["10.0.0.1", "0.0.0.1", "192.168.1.1", "fe80::1"] {
        assert!(!localhost.allows(ip(address)), "{address}");
    }
    let over = read(&["localhost,0.0.0.0/8"]).unwrap();
    assert!(over.allows(ip("0.0.0.1")) && over.allows(ip("127.0.0.1")) && !over.allows(ip("10.0.0.1")));
    let all = read(&["all"]).unwrap();
    assert!(["10.0.0.1", "::1", "fe80::1", "100.64.0.1"].iter().all(|address| all.allows(ip(address))));
}

/// The list goes to a fetcher as one argument that reads back the same.
#[test]
fn the_argument_reads_back_as_the_list() {
    for values in [&["all"][..], &["localhost,10.0.0.1"], &["fd00::/64,192.168.1.0/24,::1"]] {
        let list = read(values).unwrap();
        let argument = list.argument();
        let value = argument.strip_prefix(&format!("{FLAG}=")).unwrap();
        assert_eq!(read(&[value]).unwrap(), list, "{argument}");
    }
}

/// What the strip counts, and the exact addresses the engine's check of
/// a page load can hold.
#[test]
fn the_summary_counts_and_the_engine_gets_exact_addresses() {
    let list = read(&["10.0.0.1,10.0.0.2,192.168.1.0/24"]).unwrap();
    assert_eq!(list.summary(), Summary { all: false, localhost: false, addresses: 2, ranges: 1, page_loads_narrower: true });
    assert_eq!(list.engine_addresses(), [ip("10.0.0.1"), ip("10.0.0.2")]);
    let list = read(&["10.0.0.1"]).unwrap();
    assert_eq!(list.summary(), Summary { addresses: 1, ..Summary::default() });
    let list = read(&["localhost"]).unwrap();
    assert_eq!(list.engine_addresses(), [ip("127.0.0.1"), ip("::1")]);
    assert!(list.summary().localhost && list.summary().page_loads_narrower, "a script may reach all of 127/8, a page load two addresses");
    let list = read(&["all"]).unwrap();
    assert_eq!(list.engine_addresses(), [ip("127.0.0.1"), ip("::1")]);
    assert!(list.summary().all && list.summary().page_loads_narrower);
    let five = read(&["10.0.0.1,10.0.0.2,10.0.0.3,10.0.0.4,10.0.0.5"]).unwrap();
    assert_eq!(five.engine_addresses().len(), ENGINE_ADDRESSES);
    assert!(five.summary().page_loads_narrower);
    let four = read(&["10.0.0.1,10.0.0.2,10.0.0.3,10.0.0.4"]).unwrap();
    assert!(!four.summary().page_loads_narrower);
}

/// DEC-7315 item 5's spaces, at the edges of each block.
#[test]
fn the_listed_spaces_are_dec_7315s() {
    for (address, space) in [
        ("0.0.0.0", AddressSpace::Loopback),
        ("0.0.0.1", AddressSpace::Local),
        ("0.255.255.255", AddressSpace::Local),
        ("1.0.0.0", AddressSpace::Public),
        ("127.0.0.0", AddressSpace::Loopback),
        ("127.255.255.255", AddressSpace::Loopback),
        ("128.0.0.0", AddressSpace::Public),
        ("100.63.255.255", AddressSpace::Public),
        ("100.64.0.0", AddressSpace::Local),
        ("100.127.255.255", AddressSpace::Local),
        ("100.128.0.0", AddressSpace::Public),
        ("172.15.255.255", AddressSpace::Public),
        ("172.16.0.0", AddressSpace::Local),
        ("172.31.255.255", AddressSpace::Local),
        ("172.32.0.0", AddressSpace::Public),
        ("169.254.0.1", AddressSpace::Local),
        ("192.168.255.255", AddressSpace::Local),
        ("::", AddressSpace::Loopback),
        ("::1", AddressSpace::Loopback),
        ("::2", AddressSpace::Public),
        ("fbff::1", AddressSpace::Public),
        ("fc00::", AddressSpace::Local),
        ("fdff:ffff::1", AddressSpace::Local),
        ("fe7f::1", AddressSpace::Public),
        ("fe80::", AddressSpace::Local),
        ("feff::1", AddressSpace::Local),
        ("ff00::1", AddressSpace::Public),
        ("2001:db8::1", AddressSpace::Local),
        ("2001:db9::1", AddressSpace::Public),
        ("3fff:fff::1", AddressSpace::Local),
        ("3fff:1000::1", AddressSpace::Public),
        ("::ffff:10.0.0.1", AddressSpace::Local),
        ("::ffff:8.8.8.8", AddressSpace::Public),
    ] {
        assert_eq!(listed_space(ip(address)), space, "{address}");
    }
}
