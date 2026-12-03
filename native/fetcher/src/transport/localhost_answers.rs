//! Finding P09-2 of the security review of 3 December 2026, the browser's
//! part (TODO-7586 section 3, the engine's `judge_answer` of TODO-7587):
//! with local access allowed, the channel fetcher looks up `localhost` and
//! the names under it, and refuses an answer that leads anywhere but this
//! computer, before any of it is reached.
#![allow(clippy::arithmetic_side_effects, reason = "a test, adding a short wait to the time now")]

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::{Duration, Instant};

use neoteletext_local_access::NameRefusal;
use neoteletext_transport::{LocalRefusal, ReachError};
use protocol::local_access::{LocalAccess, LocalOutcome};

use super::{LocalReach, Within};

/// The longest a stand-in lookup may take, which answers at once.
const PATIENCE: Duration = Duration::from_secs(5);
/// An address on the internet (TEST-NET-3, RFC 5737), which nothing is to
/// be connected to.
const ELSEWHERE: [u8; 4] = [203, 0, 113, 14];
/// This computer.
const LOOPBACK: [u8; 4] = [127, 0, 0, 1];
/// An address of the local network.
const NEARBY: [u8; 4] = [192, 168, 1, 5];
/// The port asked.
const PORT: u16 = 80;

/// A stand-in resolver that answers `addresses`, whatever it is asked.
fn answering(addresses: Vec<[u8; 4]>) -> impl FnOnce(&str, u16) -> std::io::Result<Vec<SocketAddr>> + Send + 'static {
    move |_: &str, port: u16| Ok(addresses.iter().map(|&address| SocketAddr::from((address, port))).collect())
}

/// With `--allow-local-ips=all`, an answer for a name under `.localhost`
/// or for `localhost` that holds an address elsewhere, beside a loopback
/// address or not, is refused whole with its own reason and recorded as
/// refused; an answer of loopback addresses alone is reached, and another
/// name's answer is judged by the rule alone. Before the fix the public
/// address was accepted as any public address is, and the channel loaded
/// from it with the loopback address space its name gave it.
#[test]
fn a_localhost_name_answered_with_an_address_elsewhere_is_refused() {
    let reach = LocalReach::new(Some(&LocalAccess::parse(["all"]).unwrap()));
    let resolving = Arc::new(AtomicUsize::new(0));
    let within = Within { reach: &reach, until: Instant::now() + PATIENCE, resolving: &resolving };
    for (host, addresses) in [("evil.localhost", vec![ELSEWHERE]), ("mixed.localhost", vec![LOOPBACK, ELSEWHERE]), ("localhost", vec![NEARBY])] {
        let refused = within.destinations_from(host, PORT, answering(addresses));
        assert!(matches!(&refused, Err(ReachError::Refused { refusal: LocalRefusal::Name(NameRefusal::NotLoopback), .. })), "{host}: {refused:?}");
    }
    assert_eq!(within.destinations_from("good.localhost", PORT, answering(vec![LOOPBACK])).unwrap(), [SocketAddr::from((LOOPBACK, PORT))]);
    assert_eq!(
        within.destinations_from("public.example", PORT, answering(vec![ELSEWHERE])).unwrap(),
        [SocketAddr::from((ELSEWHERE, PORT))],
        "another name's public answer is the rule's to judge"
    );
    let told: Vec<(String, LocalOutcome)> = reach.take_records().into_iter().map(|record| (record.target, record.outcome)).collect();
    assert_eq!(
        told,
        [
            ("evil.localhost".to_owned(), LocalOutcome::Refused),
            ("mixed.localhost".to_owned(), LocalOutcome::Refused),
            ("localhost".to_owned(), LocalOutcome::Refused),
            ("127.0.0.1".to_owned(), LocalOutcome::Allowed),
        ]
    );
}
