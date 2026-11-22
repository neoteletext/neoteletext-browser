//! DEC-7466 items 3 and 4 in the trusted core: the line of each local
//! access request, the bound over them, and the strip's view.
#![allow(clippy::unwrap_used, reason = "a test")]

use std::time::Instant;

use protocol::local_access::{LocalAccess, LocalAccessRecord, LocalKind, LocalOutcome};

use super::{Bound, LOCAL_LOG_WINDOW, MAX_LOCAL_LOG_RECORDS_PER_WINDOW, indication, line};

fn record(outcome: LocalOutcome) -> LocalAccessRecord {
    LocalAccessRecord { target: "192.168.1.10".into(), port: 8080, kind: LocalKind::Fetch, outcome, unwritten: 0 }
}

/// A line says the time, who asked, the kind, the address and port, and
/// the outcome with its reason; nothing else of the request.
#[test]
fn a_line_says_who_asked_what_and_what_it_was_given() {
    assert_eq!(
        line(&record(LocalOutcome::NoFlag), "channel http://a.example/ch/", "2026-11-23 07:00:00 UTC"),
        "local access 2026-11-23 07:00:00 UTC: channel http://a.example/ch/: fetch to 192.168.1.10:8080, refused: the browser was not started with --allow-local-ips"
    );
    let v6 = LocalAccessRecord { target: "::1".into(), port: 443, kind: LocalKind::WebSocket, outcome: LocalOutcome::Allowed, unwritten: 0 };
    assert_eq!(line(&v6, "file opened from disk", "t"), "local access t: file opened from disk: WebSocket to [::1]:443, allowed");
    let by_name = LocalAccessRecord { target: "printer.local".into(), port: 0, kind: LocalKind::PageLoad, outcome: LocalOutcome::NotListed, unwritten: 0 };
    assert!(line(&by_name, "channel x", "t").ends_with("page load to printer.local, refused: not among the addresses --allow-local-ips allows"));
}

/// At most the bound's lines in a period; then, when the next period
/// starts, how many were not written, counting those a helper could not
/// send.
#[test]
fn the_bound_holds_and_says_how_many_were_not_written() {
    let mut bound = Bound::default();
    let start = Instant::now();
    for _ in 0..MAX_LOCAL_LOG_RECORDS_PER_WINDOW {
        assert_eq!(bound.admit(start, 0), (true, None));
    }
    assert_eq!(bound.admit(start, 0), (false, None));
    assert_eq!(bound.admit(start, 3), (false, None), "a helper's own count adds");
    let later = start + LOCAL_LOG_WINDOW;
    assert_eq!(bound.admit(later, 0), (true, Some(5)), "one, one with three more: five");
    assert_eq!(bound.admit(later, 0), (true, None), "said once");
}

/// REQ-7476: the indication's words for each kind of list, never an
/// address of it, and the page loads' count while it is narrower.
#[test]
fn the_indication_says_what_the_list_allows() {
    let said = |list: &str| indication(&LocalAccess::parse([list]).unwrap());
    assert_eq!(said("all"), "Local network access on: all; page loads: 2 addresses");
    assert_eq!(said("localhost"), "Local network access on: this computer; page loads: 2 addresses");
    assert_eq!(said("10.0.0.1"), "Local network access on: 1 address");
    assert_eq!(said("10.0.0.1,10.0.0.2,10.0.0.3,192.168.1.0/24,fd00::/64"), "Local network access on: 3 addresses, 2 ranges; page loads: 3 addresses");
    assert_eq!(said("localhost,10.0.0.1,192.168.1.0/24"), "Local network access on: this computer, 1 address, 1 range; page loads: 3 addresses");
    assert_eq!(said("10.0.0.1,10.0.0.2,10.0.0.3,10.0.0.4,10.0.0.5"), "Local network access on: 5 addresses; page loads: 4 addresses");
}
