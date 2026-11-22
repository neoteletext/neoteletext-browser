//! The browser's DEC-7466 in the web client: without `--allow-local-ips`
//! nothing on this computer or the local network is reached, by any kind
//! of request from any page; with it, only what its list names, under
//! DEC-7315's rules; and each such request is told to the trusted core
//! for its log, allowed or refused.

use protocol::local_access::{LocalAccess, LocalAccessRecord, LocalKind, LocalOutcome};
use protocol::web::{AddressSpace, ErrorKind, FILE_PAGE_IDENTITY, FILE_PAGE_SPACE, FromWebClient, RequestKind, Start, ToWebClient};

use super::support::{Client, Reply, TAB, serve};

/// A web client of the channel `channel`, loaded from this computer, as
/// the browser starts it without the flag.
fn without_the_flag(channel: &str) -> Client {
    Client::with(channel, |setup| setup.settings.local = None)
}

fn source(start: &mut Start) {
    start.kind = RequestKind::EventSource;
}

fn socket(start: &mut Start) {
    start.kind = RequestKind::WebSocket;
}

/// DEC-7466 item 1: without the flag a script's fetch, event stream and
/// WebSocket to this computer, by name and by address, and to the local
/// network, are each refused as a network error, from a channel loaded
/// from this computer itself; nothing is connected to.
#[test]
fn without_the_flag_no_kind_of_request_reaches_this_computer_or_the_local_network() {
    let server = serve(|_| Reply::ok("here").header("access-control-allow-origin", "*"));
    let mut client = without_the_flag(&server.url("/a/"));
    let targets = [
        server.url("/a/x"),
        server.at("http", "127.0.0.1", "/a/x"),
        server.at("http", "[::1]", "/a/x"),
        "http://192.168.1.10/".into(),
        "http://10.0.0.1/".into(),
    ];
    for target in &targets {
        assert_eq!(client.get(target).reason(), protocol::web::Reason::LocalOff, "fetch {target}");
        // An event stream is tried again, as one whose server is not
        // there is, so that a script cannot tell them apart (REQ-7481).
        let id = client.start(target, source);
        assert_eq!(client.next_event(), FromWebClient::Retrying(id), "event stream {target}");
        client.send(&ToWebClient::Abort(id));
        assert_eq!(client.next_event(), FromWebClient::Failed { id, error: ErrorKind::Abort, reason: protocol::web::Reason::Aborted });
        let ws = target.replacen("http:", "ws:", 1);
        assert_eq!(client.fetch(&ws, socket).reason(), protocol::web::Reason::LocalOff, "WebSocket {ws}");
    }
    assert!(server.asked().is_empty(), "nothing was connected to");
    client.finish().unwrap();
}

/// DEC-7466 item 1 with DEC-7315 version 3 item 4: a page opened from
/// disk is refused this computer without the flag for the flag's want,
/// before it would be for the permission it needs.
#[test]
fn without_the_flag_a_page_from_disk_reaches_nothing_local() {
    let server = serve(|_| Reply::ok("here").header("access-control-allow-origin", "*"));
    let mut page = Client::with(FILE_PAGE_IDENTITY, |setup| (setup.space, setup.settings.local) = (FILE_PAGE_SPACE, None));
    assert_eq!(page.get(&server.url("/x")).reason(), protocol::web::Reason::LocalOff);
    assert_eq!(page.get("http://192.168.1.10/").reason(), protocol::web::Reason::LocalOff);
    assert!(server.asked().is_empty());
    page.finish().unwrap();
}

/// DEC-7466 item 2: with the flag, a channel loaded from this computer
/// reaches what the list names and nothing else, and `all` reaches every
/// local address (here this computer's, by name and address; every test
/// server listens on 127.0.0.1).
#[test]
fn with_the_flag_only_what_the_list_names_is_reached() {
    let server = serve(|_| Reply::ok("here").header("access-control-allow-origin", "*"));
    let list = |items: &'static str| move |setup: &mut super::support::Setup| setup.settings.local = Some(LocalAccess::parse([items]).unwrap());
    let mut all = Client::with(&server.url("/a/"), list("all"));
    for target in [server.url("/a/x"), server.at("http", "127.0.0.1", "/a/x"), server.at("http", "localhost", "/a/x")] {
        assert_eq!(all.get(&target).text(), "here", "{target}");
    }
    all.finish().unwrap();
    let mut localhost = Client::with(&server.url("/a/"), list("localhost"));
    assert_eq!(localhost.get(&server.at("http", "127.0.0.1", "/a/x")).text(), "here");
    assert_eq!(localhost.get("http://192.168.1.10/").reason(), protocol::web::Reason::LocalNotListed);
    localhost.finish().unwrap();
    let mut range = Client::with(&server.url("/a/"), list("127.0.0.0/8"));
    assert_eq!(range.get(&server.at("http", "127.0.0.1", "/a/x")).text(), "here");
    assert_eq!(range.get(&server.at("http", "[::1]", "/a/x")).reason(), protocol::web::Reason::LocalNotListed);
    assert_eq!(range.fetch(&server.at("ws", "[::1]", "/a/x"), socket).reason(), protocol::web::Reason::LocalNotListed);
    range.finish().unwrap();
}

/// DEC-7466 item 4: each request for an address on this computer or the
/// local network is told to the trusted core, allowed or refused, with
/// its tab, the address and port as connected or asked, its kind and its
/// outcome; nothing else of the request. A public address is not.
#[test]
fn each_local_access_request_is_told_for_the_log() {
    let server = serve(|_| Reply::ok("here").header("access-control-allow-origin", "*"));
    let port = server.port;
    let mut client = Client::with(&server.url("/a/"), |setup| setup.settings.local = Some(LocalAccess::parse(["127.0.0.1"]).unwrap()));
    assert_eq!(client.get(&server.at("http", "127.0.0.1", "/a/x")).text(), "here");
    let id = client.start(&server.at("http", "[::1]", "/a/x"), source);
    assert_eq!(client.next_event(), FromWebClient::Retrying(id), "tried again, as any stream whose server is not there");
    client.send(&ToWebClient::Abort(id));
    assert_eq!(client.next_event(), FromWebClient::Failed { id, error: ErrorKind::Abort, reason: protocol::web::Reason::Aborted });
    assert_eq!(client.fetch(&format!("ws://192.168.1.10:{port}/"), socket).reason(), protocol::web::Reason::LocalNotListed);
    let record = |target: &str, kind, outcome| (TAB, LocalAccessRecord { target: target.into(), port, kind, outcome, unwritten: 0 });
    assert_eq!(
        client.local,
        [
            record("127.0.0.1", LocalKind::Fetch, LocalOutcome::Allowed),
            record("::1", LocalKind::EventStream, LocalOutcome::NotListed),
            record("192.168.1.10", LocalKind::WebSocket, LocalOutcome::NotListed),
        ]
    );
    client.finish().unwrap();
    // Without the flag, the refusal says so; a page from the internet
    // that would need the viewer's permission says that.
    let mut off = without_the_flag(&server.url("/a/"));
    assert_eq!(off.get(&server.at("http", "127.0.0.1", "/a/x")).reason(), protocol::web::Reason::LocalOff);
    assert_eq!(off.local, [record("127.0.0.1", LocalKind::Fetch, LocalOutcome::NoFlag)]);
    off.finish().unwrap();
    let secure = super::support::serve_tls(&["http/1.1"], |_| Reply::ok("secure"));
    let mut public = Client::with(&secure.at("https", "public.test", "/a/"), |setup| setup.space = AddressSpace::Public);
    assert_eq!(public.get(&secure.at("https", "127.0.0.1", "/a/x")).reason(), protocol::web::Reason::DevicePermission);
    assert_eq!(
        public.local,
        [(
            TAB,
            LocalAccessRecord { target: "127.0.0.1".into(), port: secure.port, kind: LocalKind::Fetch, outcome: LocalOutcome::NeedsPermission, unwritten: 0 }
        )]
    );
    public.finish().unwrap();
}

/// REQ-7478 in the web client: without the flag a local name is refused
/// before any lookup, the resolver asked nothing (a numeric host such as
/// `127.1` the URL parser has already made an address, judged as one); with the flag a local name is
/// resolved and its answers judged. Each refusal is the one network error
/// and a record of a local name.
#[test]
fn a_local_name_is_refused_before_any_lookup() {
    use std::sync::{Arc, Mutex};
    let asked = Arc::new(Mutex::new(Vec::<String>::new()));
    let start = |local: Option<LocalAccess>, asked: &Arc<Mutex<Vec<String>>>| {
        let asked = Arc::clone(asked);
        Client::with("http://site.test:8080/a/", move |setup| {
            setup.settings.local = local;
            setup.settings.names = Some(std::rc::Rc::new(move |name: &str, port: u16| {
                asked.lock().unwrap().push(name.to_owned());
                vec![std::net::SocketAddr::new(super::support::HERE, port)]
            }));
        })
    };
    let mut client = start(None, &asked);
    for address in ["http://printer.local/", "http://router/", "http://nas.lan/", "http://db.internal/", "http://x.home.arpa/", "http://a.localhost/"] {
        assert_eq!(client.get(address).reason(), protocol::web::Reason::LocalName, "{address}");
    }
    assert!(asked.lock().unwrap().is_empty(), "no lookup: {:?}", asked.lock().unwrap());
    assert!(client.local.iter().all(|(_, record)| record.outcome == LocalOutcome::LocalName && record.kind == LocalKind::Fetch));
    assert_eq!(client.local.len(), 6);
    client.finish().unwrap();
    let mut flagged = start(Some(LocalAccess::parse(["localhost"]).unwrap()), &asked);
    // A port a browser may ask, so that the request comes to its lookup.
    let _ = flagged.get("http://printer.local:8080/");
    assert_eq!(*asked.lock().unwrap(), ["printer.local"], "resolved with the flag, its answer then judged");
    flagged.finish().unwrap();
}

/// REQ-7481 (DEC-7467 item 3): a script is given one and the same network
/// error whether its host does not exist, is a local name refused before
/// any lookup, resolves to an address on the local network, or refuses the
/// connection. For a fetch and a WebSocket the answer is the Fetch
/// standard's network error, differing in the reason alone, which the
/// script host gives only to the developer log (its test
/// `a_failures_reason_is_logged_and_not_given`); an event stream is tried
/// again for each, as one whose server is not there. On the code before
/// this branch a local name was resolved like any other, and its answer
/// reached.
#[test]
fn a_script_sees_one_network_error_for_every_cause() {
    let closed = std::net::TcpListener::bind((super::support::HERE, 0)).unwrap().local_addr().unwrap().port();
    let mut client = Client::with("http://site.test:8080/a/", move |setup| {
        (setup.space, setup.settings.local) = (AddressSpace::Public, None);
        setup.settings.taken_as_public = vec![super::support::HERE];
        setup.settings.names = Some(std::rc::Rc::new(move |name: &str, port: u16| match name {
            "inside.test" => vec![std::net::SocketAddr::from(([10, 0, 0, 5], port))],
            "closed.test" => vec![std::net::SocketAddr::new(super::support::HERE, closed)],
            "site.test" => vec![std::net::SocketAddr::new(super::support::HERE, port)],
            _ => Vec::new(),
        }));
    });
    let causes = [
        ("nothing.test:8080", protocol::web::Reason::Connection),
        ("printer.local:8080", protocol::web::Reason::LocalName),
        ("inside.test:8080", protocol::web::Reason::LocalOff),
        ("closed.test:8080", protocol::web::Reason::Connection),
    ];
    for (host, cause) in causes {
        // `reason` holds the error to the network error itself.
        assert_eq!(client.get(&format!("http://{host}/x")).reason(), cause, "fetch {host}");
        assert_eq!(client.fetch(&format!("ws://{host}/x"), socket).reason(), cause, "WebSocket {host}");
        let id = client.start(&format!("http://{host}/events"), source);
        assert_eq!(client.next_event(), FromWebClient::Retrying(id), "{host}: tried again, as any stream whose server is not there");
        client.send(&ToWebClient::Abort(id));
        assert_eq!(client.next_event(), FromWebClient::Failed { id, error: ErrorKind::Abort, reason: protocol::web::Reason::Aborted });
    }
    client.finish().unwrap();
}
