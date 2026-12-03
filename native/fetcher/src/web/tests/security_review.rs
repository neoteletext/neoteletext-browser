//! The web client's fixes for the security review of 3 December 2026
//! (TODO-7586, the web client's policy; TODO-7273, its rates): rule P8
//! for a channel that is not a secure context (finding P09-1), the
//! declared address space judged before a request is written (P08-3), a
//! `localhost` name's answer that leads elsewhere refused (P09-2), TLS
//! sessions forgotten with the jar and kept apart by credentials (P08-2),
//! and a whole partition's rates over all its tabs (P02-3).

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::rc::Rc;
use std::time::{Duration, Instant};

use protocol::local_access::LocalOutcome;
use protocol::web::{
    AddressSpace, Credentials, ErrorKind, FromWebClient, MAX_PARTITION_REQUESTS_PER_SECOND, MAX_PARTITION_STREAM_OPENS_PER_MINUTE, MAX_REQUEST_BODY_BYTES,
    Reason, RequestKind, Start, ToWebClient,
};
use rustls::HandshakeKind;

use super::support::{Client, HERE, Piece, Reply, TOKEN, serve, serve_tls};
use crate::web::limits::START_BURST;
use crate::web::rate::PartitionRates;

/// An address on the internet (TEST-NET-3, RFC 5737), which nothing is to
/// be connected to.
const ELSEWHERE: IpAddr = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 14));
/// The tabs a channel is open in, for the partition's rates.
const TABS: u32 = 4;

/// The client of a channel at `channel`, held to rule P8 as a channel
/// that is not a secure context is outside the tests.
fn held(channel: &str) -> Client {
    Client::with(channel, |setup| setup.settings.plain_channel_unheld = false)
}

/// Rule P8 (DEC-7282 item 3, finding P09-1): a channel on plain `http`
/// beyond this computer reaches only itself. Its fetch of another origin,
/// with credentials or over `https`, of its own origin outside its folder,
/// a redirect out of it, an event stream and a WebSocket elsewhere each
/// fail as a network error, and the server is asked none of them. A
/// channel that is a secure context, here by the name `localhost`, reaches
/// another origin as the other rules allow. Before the fix every one of
/// them was sent.
#[test]
fn a_plain_channels_scripts_reach_only_their_own_channel() {
    let server = serve(|asked| {
        let host = asked.header("host").unwrap_or_default();
        let port = host.rsplit(':').next().unwrap_or_default().to_owned();
        match asked.target.as_str() {
            "/a/out" => Reply::to(302, &format!("http://other.example:{port}/x")),
            _ => Reply::ok("answered").header("access-control-allow-origin", "*"),
        }
    });
    let mut client = held(&server.at("http", "host.example", "/a/"));
    assert_eq!(client.get(&server.at("http", "host.example", "/a/x")).text(), "answered");
    let include = |start: &mut Start| start.credentials = Credentials::Include;
    for outside in [server.at("http", "other.example", "/x"), server.at("http", "host.example", "/b/x"), server.at("https", "other.example", "/x")] {
        assert_eq!(client.fetch(&outside, include).reason(), Reason::OutsideChannel, "{outside}");
    }
    assert_eq!(client.get(&server.at("http", "host.example", "/a/out")).reason(), Reason::OutsideChannel, "a redirect out of the channel");
    let source = |start: &mut Start| start.kind = RequestKind::EventSource;
    assert_eq!(client.fetch(&server.at("http", "other.example", "/events"), source).reason(), Reason::OutsideChannel);
    let socket = |start: &mut Start| start.kind = RequestKind::WebSocket;
    assert_eq!(client.fetch(&server.at("ws", "other.example", "/live"), socket).reason(), Reason::OutsideChannel);
    let asked: Vec<String> = server.asked().into_iter().map(|asked| asked.target).collect();
    assert_eq!(asked, ["/a/x", "/a/out"], "nothing outside the channel was asked");
    client.finish().unwrap();

    let mut secure = held(&server.at("http", "localhost", "/a/"));
    assert_eq!(secure.get(&server.at("http", "other.example", "/x")).text(), "answered", "a secure context reaches another origin");
    secure.finish().unwrap();
}

/// Finding P08-3 (TODO-7316 item 10, DEC-7401 item 6): a fetch a script
/// declared local (`targetAddressSpace: "local"`), from a channel loaded
/// over `https`, whose address turns out to be elsewhere is refused before
/// a byte of it is written, on a new connection and on a kept one. Before
/// the fix the whole request was sent, in clear, and only its answer
/// refused.
#[test]
fn a_request_declared_local_is_refused_before_a_byte_is_sent() {
    let server = serve(|_| Reply::ok("answered").header("access-control-allow-origin", "*"));
    let mut client = Client::new(&format!("https://localhost:{}/a/", server.port));
    let declared = |start: &mut Start| start.target_space = Some(AddressSpace::Local);
    // A name that resolves to this computer, not to the local network.
    assert_eq!(client.fetch(&server.at("http", "site.test", "/new"), declared).reason(), Reason::LocalRefused);
    assert!(server.asked().is_empty(), "nothing was written on the new connection");
    assert_eq!(client.get(&server.at("http", "localhost", "/first")).text(), "answered");
    assert_eq!(client.fetch(&server.at("http", "localhost", "/kept"), declared).reason(), Reason::LocalRefused);
    let asked: Vec<String> = server.asked().into_iter().map(|asked| asked.target).collect();
    assert_eq!(asked, ["/first"], "nothing was written on the kept connection");
    client.finish().unwrap();
}

/// Finding P09-2, the web client's lookups: with local access allowed, a
/// name under `.localhost` that the resolver answers with an address
/// elsewhere is refused whole and recorded as refused, and nothing is
/// connected to; one answered with this computer is reached. Before the
/// fix the address elsewhere was connected to, as any public address is.
#[test]
fn a_localhost_name_answered_elsewhere_is_refused_by_the_web_client() {
    let server = serve(|_| Reply::ok("here").header("access-control-allow-origin", "*"));
    let mut client = Client::with(&server.at("http", "localhost", "/a/"), |setup| {
        setup.settings.names = Some(Rc::new(|host: &str, port: u16| vec![SocketAddr::new(if host.starts_with("evil.") { ELSEWHERE } else { HERE }, port)]));
        setup.settings.open_deadline = Duration::from_millis(300);
    });
    assert_eq!(client.get(&server.at("http", "good.localhost", "/x")).text(), "here");
    assert_eq!(client.get(&server.at("http", "evil.localhost", "/x")).reason(), Reason::LocalRefused);
    assert!(
        client.local.iter().any(|(_, record)| record.target == "evil.localhost" && record.outcome == LocalOutcome::Refused),
        "the refusal is told for the log: {:?}",
        client.local
    );
    assert_eq!(server.asked().len(), 1);
    client.finish().unwrap();
}

/// Finding P08-2: TLS sessions are forgotten with the jar, and a request
/// without credentials never resumes a session given to one with them.
/// The server closes each connection after its answer, so every request
/// makes a handshake: the second resumes the first's session, the one
/// after the jar is forgotten is full, so is the first without
/// credentials, and the next without credentials resumes that one's.
/// Before the fix every handshake after the first resumed.
#[test]
fn forgetting_the_jar_and_leaving_out_credentials_each_need_a_full_handshake() {
    let server = serve_tls(&["http/1.1"], |_| Reply::ok("secure").header("connection", "close"));
    let mut client = Client::new(&server.at("https", "localhost", "/a/"));
    let own = server.at("https", "localhost", "/a/x");
    let omit = |start: &mut Start| start.credentials = Credentials::Omit;
    assert_eq!(client.get(&own).text(), "secure");
    assert_eq!(client.get(&own).text(), "secure");
    client.send(&ToWebClient::ForgetJar);
    assert_eq!(client.get(&own).text(), "secure");
    assert_eq!(client.fetch(&own, omit).text(), "secure");
    assert_eq!(client.fetch(&own, omit).text(), "secure");
    assert_eq!(server.handshakes(), [HandshakeKind::Full, HandshakeKind::Resumed, HandshakeKind::Full, HandshakeKind::Full, HandshakeKind::Resumed]);
    client.finish().unwrap();
}

/// How a request a test started and aborted at once ended: refused for a
/// rate, with its reason, or admitted and then aborted.
fn started_and_aborted(client: &mut Client, tab: u32, url: &str, kind: RequestKind) -> Option<Reason> {
    let id = client.start_in(tab, url, |start| start.kind = kind);
    client.send_as(tab, &TOKEN, &ToWebClient::Abort(id));
    loop {
        match client.next_event() {
            FromWebClient::Failed { id: of, error: ErrorKind::Abort, .. } if of == id => return None,
            FromWebClient::Failed { id: of, reason, .. } if of == id => return Some(reason),
            FromWebClient::Head(_) | FromWebClient::Opened { .. } => {}
            other => panic!("request {id} was sent {other:?}"),
        }
    }
}

/// Finding P02-3 (TODO-7273, DEC-7282 item 8): the starting and aborting
/// of the kept `fetchabort2.js`, from four tabs of one channel, each tab
/// within its own rate, is held to the partition's rate: the starts past
/// it fail for it, and those let through are no more than a second's worth
/// and the time's. Before the fix each tab had its own rate and nothing
/// was above them, so four tabs started four times as many.
#[test]
fn four_tabs_of_one_channel_are_held_to_the_partitions_rate() {
    let server = serve(|_| Reply::new(200).then(Piece::Hang));
    let mut client = Client::new(&server.url("/a/"));
    let began = Instant::now();
    let mut outcomes = Vec::new();
    for _ in 0..START_BURST {
        for tab in 1..=TABS {
            outcomes.push(started_and_aborted(&mut client, tab, &server.url("/a/slow"), RequestKind::Fetch));
        }
    }
    let millis = began.elapsed().as_millis();
    let admitted = outcomes.iter().filter(|outcome| outcome.is_none()).count();
    let partition = u128::from(MAX_PARTITION_REQUESTS_PER_SECOND);
    assert!(outcomes.iter().all(|outcome| matches!(outcome, None | Some(Reason::PartitionRate))), "only the partition's rate refuses: {outcomes:?}");
    assert!(admitted < outcomes.len(), "the partition's rate refused some of {} starts in {millis} ms", outcomes.len());
    assert!(u128::try_from(admitted).unwrap() <= partition + partition * millis / 1000 + 1, "{admitted} admitted in {millis} ms");
    client.finish().unwrap();
}

/// Finding P02-3: the event streams opened in four tabs of one channel,
/// each tab within its own bounds, are held to the partition's opens a
/// minute; those past it fail for it. Before the fix nothing held them
/// across tabs.
#[test]
fn event_streams_opened_in_four_tabs_are_held_to_the_partitions_rate() {
    /// The streams each tab opens: together, more than the partition's
    /// minute's worth.
    const EACH: u32 = MAX_PARTITION_STREAM_OPENS_PER_MINUTE / TABS + 2;
    let server = serve(|_| Reply::new(200).header("content-type", "text/event-stream").then(Piece::Hang));
    let mut client = Client::new(&server.url("/a/"));
    let began = Instant::now();
    let mut outcomes = Vec::new();
    for _ in 0..EACH {
        for tab in 1..=TABS {
            outcomes.push(started_and_aborted(&mut client, tab, &server.url("/a/events"), RequestKind::EventSource));
        }
    }
    let seconds = u128::from(began.elapsed().as_secs());
    let admitted = u128::try_from(outcomes.iter().filter(|outcome| outcome.is_none()).count()).unwrap();
    assert!(outcomes.iter().all(|outcome| matches!(outcome, None | Some(Reason::StreamRate))), "{outcomes:?}");
    let minute = u128::from(MAX_PARTITION_STREAM_OPENS_PER_MINUTE);
    assert!(admitted <= minute + minute * (seconds + 1) / 60, "{admitted} opened in {seconds} s");
    assert!(admitted < u128::from(EACH * TABS), "some were refused");
    client.finish().unwrap();
}

/// Finding P02-3: a partition's bytes sent a second let the largest body
/// through twice from a full allowance, refuse a third at once, and let
/// one through again after half a second.
#[test]
fn a_partitions_bytes_sent_are_held_to_its_rate() {
    let now = Instant::now();
    let rates = PartitionRates::new(now);
    let largest = u64::try_from(MAX_REQUEST_BODY_BYTES).unwrap();
    assert!(rates.bytes_sent.try_take(largest, now) && rates.bytes_sent.try_take(largest, now));
    assert!(!rates.bytes_sent.try_take(largest, now), "past a second's worth");
    assert!(rates.bytes_sent.try_take(largest, now + Duration::from_millis(500)), "half a second later");
}
