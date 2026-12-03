//! A tab's request bodies are held to bounds (security review of 3
//! December 2026, P08-1; TODO-7601 section 1): a script host compromised
//! by a channel's script can leave bodies arriving and never end them, and
//! the web client holds no more of them than an honest host could have.

use std::time::Duration;

use protocol::web::{BodySource, ErrorKind, FromWebClient, MAX_CHUNK_BYTES, MAX_REQUEST_BODY_BYTES, MAX_REQUESTS_IN_FLIGHT, Reason, ToWebClient};

use super::support::{Client, Reply, TOKEN, serve};

/// How long a test waits for a refusal that the code before the fix never
/// sent: the web client answers within milliseconds when it does.
const REFUSAL: Duration = Duration::from_secs(5);

/// A start of a streamed `POST` of `url` in the tab `tab`.
fn upload(client: &mut Client, tab: u32, url: &str) -> u32 {
    client.start_in(tab, url, |start| (start.method, start.body) = ("POST".into(), BodySource::Stream))
}

/// Sends `bytes` bytes of the body of the request `id` of the tab `tab`,
/// in pieces of at most `MAX_CHUNK_BYTES`.
fn send_body(client: &mut Client, tab: u32, id: u32, mut bytes: usize) {
    while bytes > 0 {
        let piece = bytes.min(MAX_CHUNK_BYTES);
        client.send_as(tab, &TOKEN, &ToWebClient::RequestBody { id, bytes: vec![0; piece] });
        bytes -= piece;
    }
}

/// P08-1: a tab may have as many bodies arriving as its script host may
/// have fetches under way, and one more start with a body is refused as
/// busy, not held. Before the fix every start was held, and no event
/// came.
#[test]
fn a_tab_has_no_more_bodies_arriving_than_its_fetches() {
    let server = serve(|_| Reply::ok("taken"));
    let mut client = Client::new(&server.url("/a/"));
    let url = server.url("/a/upload");
    for _ in 0..MAX_REQUESTS_IN_FLIGHT {
        let id = upload(&mut client, 1, &url);
        send_body(&mut client, 1, id, 1);
    }
    let refused = upload(&mut client, 1, &url);
    assert_eq!(
        client.next_within(REFUSAL),
        Some(FromWebClient::Failed { id: refused, error: ErrorKind::Network, reason: Reason::Busy }),
        "one body more than the fetches a host may have"
    );
    // Another tab is not held back by this one's.
    let other = upload(&mut client, 2, &url);
    client.send_as(2, &TOKEN, &ToWebClient::RequestBodyEnd(other));
    assert_eq!(client.outcome(other).text(), "taken");
    client.finish().unwrap();
}

/// P08-1: the bytes of the bodies the process holds have a bound, whatever
/// the number of tabs. Two tabs each fill every upload they may have to
/// the bound on a body, about 256 MiB together; a third tab's body is
/// then refused as too large once past the bound. Before the fix it was
/// held, as every further tab's would have been.
#[test]
fn the_process_holds_no_more_body_bytes_than_its_bound() {
    let server = serve(|_| Reply::ok("taken"));
    let mut client = Client::new(&server.url("/a/"));
    let url = server.url("/a/upload");
    for tab in [1, 2] {
        for _ in 0..MAX_REQUESTS_IN_FLIGHT {
            let id = upload(&mut client, tab, &url);
            send_body(&mut client, tab, id, MAX_REQUEST_BODY_BYTES);
        }
    }
    assert_eq!(client.next_within(Duration::from_millis(200)), None, "every body up to the bound is held");
    let third = upload(&mut client, 3, &url);
    // Past the room the two tabs leave: the keepalive bodies' share of
    // each tab's bound, 128 KiB in all.
    send_body(&mut client, 3, third, 3 * MAX_CHUNK_BYTES);
    assert_eq!(
        client.next_within(REFUSAL),
        Some(FromWebClient::Failed { id: third, error: ErrorKind::Network, reason: Reason::TooLarge }),
        "a piece past what the process may hold"
    );
    client.finish().unwrap();
}
