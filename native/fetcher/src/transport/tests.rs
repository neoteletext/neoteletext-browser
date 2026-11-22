//! The transport's tests: connections direct and through an HTTP or SOCKS
//! proxy, played by servers in this process, and the refusals.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic, clippy::arithmetic_side_effects, reason = "a test")]

use super::*;
use neoteletext_web::port::{LinkState, Received, Security, Transport};
use std::io::{ErrorKind as IoErrorKind, Read, Write};
use std::net::TcpListener;
use std::time::Instant;

use neoteletext_web::proxy::Proxy;

/// What the test's proxy does with a connection.
#[derive(Clone, Copy)]
enum Proxying {
    HttpAllows,
    /// Allows, and the host's first bytes come in the same write.
    HttpAllowsWithBytes,
    HttpRefuses,
    SocksAllows,
    SocksRefuses,
    Silent,
}

/// A proxy on this computer: it answers one connection as told, then
/// echoes what the tunnel carries.
fn proxy(proxying: Proxying) -> (Proxy, std::thread::JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let kind = if matches!(proxying, Proxying::SocksAllows | Proxying::SocksRefuses) { "socks5" } else { "http" };
    let handle = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let mut asked = Vec::new();
        let mut byte = [0_u8; 1];
        match proxying {
            Proxying::HttpAllows | Proxying::HttpAllowsWithBytes | Proxying::HttpRefuses => {
                while !asked.ends_with(b"\r\n\r\n") && socket.read(&mut byte).unwrap() == 1 {
                    asked.push(byte[0]);
                }
                let answer: &[u8] = match proxying {
                    Proxying::HttpAllows => b"HTTP/1.1 200 Connection established\r\n\r\n",
                    Proxying::HttpAllowsWithBytes => b"HTTP/1.1 200 Connection established\r\n\r\nfirst",
                    _ => b"HTTP/1.1 403 Forbidden\r\n\r\n",
                };
                socket.write_all(answer).unwrap();
            }
            Proxying::SocksAllows | Proxying::SocksRefuses => {
                let mut greeting = [0_u8; 3];
                socket.read_exact(&mut greeting).unwrap();
                asked.extend(greeting);
                socket.write_all(&[5, 0]).unwrap();
                let mut head = [0_u8; 5];
                socket.read_exact(&mut head).unwrap();
                // An IPv4 address (type 1, RFC 1928 section 5) has three
                // bytes after the head's last; a name, its length's worth;
                // then the port.
                let after = if head[3] == SOCKS_IPV4 { 3 } else { usize::from(head[4]) };
                let mut rest = vec![0_u8; after + 2];
                socket.read_exact(&mut rest).unwrap();
                asked.extend(head);
                asked.extend(&rest);
                let reply = if matches!(proxying, Proxying::SocksAllows) { 0 } else { 5 };
                socket.write_all(&[5, reply, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
            }
            // Holds the connection and says nothing, for longer than the
            // connection may take.
            Proxying::Silent => std::thread::sleep(CONNECT_DEADLINE + Duration::from_secs(2)),
        }
        let mut echo = [0_u8; 64];
        if let Ok(count) = socket.read(&mut echo) {
            let _ = socket.write_all(&echo[..count]);
        }
        asked
    });
    (Proxy::parse(&format!("{kind}://127.0.0.1:{port}")).unwrap(), handle)
}

/// SOCKS5's address type of an IPv4 address (RFC 1928 section 5).
const SOCKS_IPV4: u8 = 1;

/// The destination the proxy tests ask for: a public address written out
/// (TEST-NET-3, RFC 5737), since the name is resolved here and no test
/// may ask the system resolver (DEC-637 version 4).
const DESTINATION: &str = "203.0.113.7";

/// No local address may be reached directly: the browser started
/// without `--allow-local-ips`.
fn no_local() -> LocalReach {
    LocalReach::new(None)
}

/// The test servers' addresses, allowed as `--allow-local-ips=localhost`
/// allows them: `localhost` resolves to `::1` beside 127.0.0.1, and an
/// answer holding an address refused is refused whole (REQ-7480).
fn this_computer() -> LocalReach {
    LocalReach::new(Some(&LocalAccess::parse(["localhost"]).unwrap()))
}

/// No local address may be reached as a destination, and every
/// connection goes through `proxy`, whose own address is reached for it.
fn proxied(proxy: &Proxy) -> LocalReach {
    LocalReach::through(Gateway::new(None, Some(proxy)))
}

fn tcp(proxy: &Proxy) -> Tcp {
    Tcp::new(Arc::new(|| {}), proxied(proxy))
}

/// The connection's state once it is no longer opening, within the
/// connect limit and a little.
fn settled(tcp: &mut Tcp, connection: ConnectionId) -> LinkState {
    let started = Instant::now();
    loop {
        match tcp.state(connection) {
            LinkState::Connecting if started.elapsed() < CONNECT_DEADLINE + Duration::from_secs(1) => std::thread::sleep(Duration::from_millis(1)),
            state => return state,
        }
    }
}

/// Reads what comes back through the tunnel, within a second.
fn echoed(tcp: &mut Tcp) -> Vec<u8> {
    let started = Instant::now();
    let mut buffer = [0_u8; 64];
    while started.elapsed() < Duration::from_secs(1) {
        if let Ok(Received::Data(count)) = tcp.receive(ConnectionId::Fetch, &mut buffer) {
            return buffer[..count].to_vec();
        }
        std::thread::yield_now();
    }
    Vec::new()
}

/// Requirement 19.10: an HTTP proxy is asked by CONNECT for the host
/// and port, and the connection is its tunnel.
#[test]
fn a_connection_goes_through_an_http_proxy() {
    let (proxy, server) = proxy(Proxying::HttpAllows);
    let mut tcp = tcp(&proxy);
    tcp.connect(ConnectionId::Fetch, DESTINATION, 80, Security::Plain).unwrap();
    assert!(matches!(settled(&mut tcp, ConnectionId::Fetch), LinkState::Open(_)));
    assert!(!tcp.take_proxy_failure());
    tcp.send(ConnectionId::Fetch, b"through").unwrap();
    assert_eq!(echoed(&mut tcp), b"through");
    let asked = String::from_utf8(server.join().unwrap()).unwrap();
    assert!(asked.starts_with(&format!("CONNECT {DESTINATION}:80 HTTP/1.1\r\n")), "{asked}");
    // The peer the agent is told is the destination's checked address,
    // which the proxy was asked for (the engine's REQ-3695 item 2).
    let checked = DESTINATION.parse::<std::net::Ipv4Addr>().unwrap().octets();
    assert!(matches!(tcp.state(ConnectionId::Fetch), LinkState::Open(IpAddress::V4(peer)) if peer == checked), "the peer is the destination");
}

/// `certificate-errors.md` section 3: each of the TLS library's
/// certificate errors is told apart, and any other handshake failure is
/// one kind.
#[test]
fn certificate_failures_are_told_apart() {
    use rustls::CertificateError as Certificate;
    let of = |error: rustls::Error| certificate_problem(&std::io::Error::new(std::io::ErrorKind::InvalidData, error));
    assert_eq!(of(rustls::Error::InvalidCertificate(Certificate::Expired)), CertificateProblem::Expired);
    assert_eq!(of(rustls::Error::InvalidCertificate(Certificate::NotValidYet)), CertificateProblem::NotYetValid);
    assert_eq!(of(rustls::Error::InvalidCertificate(Certificate::UnknownIssuer)), CertificateProblem::UnknownIssuer);
    assert_eq!(of(rustls::Error::InvalidCertificate(Certificate::NotValidForName)), CertificateProblem::WrongHost);
    assert_eq!(of(rustls::Error::InvalidCertificate(Certificate::Revoked)), CertificateProblem::Revoked);
    assert_eq!(of(rustls::Error::InvalidCertificate(Certificate::BadSignature)), CertificateProblem::Invalid);
    assert_eq!(of(rustls::Error::DecryptError), CertificateProblem::Handshake);
    assert_eq!(certificate_problem(&std::io::Error::from(std::io::ErrorKind::ConnectionReset)), CertificateProblem::Handshake);
}

/// A server that does not speak TLS fails the handshake: the connection
/// fails and the refusal is reported once, as a failed handshake.
#[test]
fn a_failed_handshake_is_reported_once() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let _ = socket.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\nnot a TLS server");
    });
    let mut tcp = Tcp::new(Arc::new(|| {}), this_computer());
    tcp.connect(ConnectionId::Fetch, "127.0.0.1", port, Security::Tls).unwrap();
    assert!(matches!(settled(&mut tcp, ConnectionId::Fetch), LinkState::Failed));
    assert_eq!(tcp.take_certificate_refusal(), Some(CertificateProblem::Handshake));
    assert_eq!(tcp.take_certificate_refusal(), None, "once");
    assert!(!tcp.take_proxy_failure());
    server.join().unwrap();
}

/// The engine's E.102: the host's bytes that arrive with the proxy's
/// answer are the connection's first, not lost.
#[test]
fn the_hosts_first_bytes_after_the_proxys_answer_are_kept() {
    let (proxy, server) = proxy(Proxying::HttpAllowsWithBytes);
    let mut tcp = tcp(&proxy);
    tcp.connect(ConnectionId::Fetch, DESTINATION, 80, Security::Plain).unwrap();
    assert!(matches!(settled(&mut tcp, ConnectionId::Fetch), LinkState::Open(_)));
    assert_eq!(echoed(&mut tcp), b"first");
    tcp.send(ConnectionId::Fetch, b"then").unwrap();
    assert_eq!(echoed(&mut tcp), b"then");
    server.join().unwrap();
}

/// Requirement 19.10 and DEC-637 version 4: a SOCKS5 proxy, no
/// authentication, given the destination's checked address.
#[test]
fn a_connection_goes_through_a_socks5_proxy() {
    let (proxy, server) = proxy(Proxying::SocksAllows);
    let mut tcp = tcp(&proxy);
    tcp.connect(ConnectionId::Fetch, DESTINATION, 443, Security::Plain).unwrap();
    assert!(matches!(settled(&mut tcp, ConnectionId::Fetch), LinkState::Open(_)));
    tcp.send(ConnectionId::Fetch, b"socks").unwrap();
    assert_eq!(echoed(&mut tcp), b"socks");
    let asked = server.join().unwrap();
    let mut expected = vec![5, 1, 0, 5, 1, 0, 1];
    expected.extend(DESTINATION.parse::<std::net::Ipv4Addr>().unwrap().octets());
    expected.extend(443_u16.to_be_bytes());
    assert_eq!(asked, expected);
}

/// Requirement 19.10: a proxy that refuses fails the connection, and
/// the fetcher hears it was the proxy; nothing goes direct.
#[test]
fn a_refusal_fails_the_connection() {
    for proxying in [Proxying::HttpRefuses, Proxying::SocksRefuses] {
        let (proxy, server) = proxy(proxying);
        let mut tcp = tcp(&proxy);
        tcp.connect(ConnectionId::Fetch, DESTINATION, 80, Security::Plain).unwrap();
        assert!(matches!(settled(&mut tcp, ConnectionId::Fetch), LinkState::Failed));
        assert!(tcp.take_proxy_failure());
        assert!(!tcp.take_proxy_failure(), "said once");
        drop(server.join());
    }
    // No proxy listening at all is the proxy's failure too.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut tcp = tcp(&Proxy::parse(&format!("http://127.0.0.1:{port}")).unwrap());
    tcp.connect(ConnectionId::Fetch, DESTINATION, 80, Security::Plain).unwrap();
    assert!(matches!(settled(&mut tcp, ConnectionId::Fetch), LinkState::Failed));
    assert!(tcp.take_proxy_failure());
}

/// Requirement 19.10: a proxy that does not answer fails the connection
/// within the connect limit; and the loop is never held while it is
/// waited on (REQ-INT-135): connecting returns at once, and the other
/// connections go on. Before this, a silent proxy held the fetcher's
/// one loop for the whole ten seconds.
#[test]
fn a_silent_proxy_fails_in_time_and_holds_nothing_up() {
    let (proxy, server) = proxy(Proxying::Silent);
    let mut tcp = tcp(&proxy);
    let started = Instant::now();
    tcp.connect(ConnectionId::Fetch, DESTINATION, 80, Security::Plain).unwrap();
    assert!(started.elapsed() < Duration::from_millis(100), "connecting returned at once: {:?}", started.elapsed());
    assert!(matches!(tcp.state(ConnectionId::Fetch), LinkState::Connecting));
    assert_eq!(tcp.receive(ConnectionId::Fetch, &mut [0; 8]), Ok(Received::Nothing), "nothing yet, and no waiting");
    assert!(matches!(settled(&mut tcp, ConnectionId::Fetch), LinkState::Failed));
    assert!(started.elapsed() < CONNECT_DEADLINE + Duration::from_secs(1), "{:?}", started.elapsed());
    assert!(tcp.take_proxy_failure());
    drop(server.join());
}

/// Requirement 5.8: the TLS handshake, now on the connection's own
/// thread, completes against a real host, and the connection carries
/// a request and its answer. It needs the internet, so it runs only
/// when asked: `cargo test -- --ignored`.
#[test]
#[ignore = "needs the internet"]
fn a_tls_connection_opens_on_its_thread_and_answers() {
    let mut tcp = Tcp::new(Arc::new(|| {}), no_local());
    tcp.connect(ConnectionId::Fetch, "example.com", 443, Security::Tls).unwrap();
    assert!(matches!(tcp.state(ConnectionId::Fetch), LinkState::Connecting | LinkState::Open(_)));
    assert!(matches!(settled(&mut tcp, ConnectionId::Fetch), LinkState::Open(_)));
    tcp.send(ConnectionId::Fetch, b"HEAD / HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n").unwrap();
    let started = Instant::now();
    let mut answer = Vec::new();
    let mut buffer = [0_u8; 1024];
    while started.elapsed() < Duration::from_secs(10) && !answer.starts_with(b"HTTP/1.1 ") {
        match tcp.receive(ConnectionId::Fetch, &mut buffer) {
            Ok(Received::Data(count)) => answer.extend_from_slice(&buffer[..count]),
            Ok(Received::Closed) => break,
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    assert!(answer.starts_with(b"HTTP/1.1 "), "{}", String::from_utf8_lossy(&answer));
}

/// A connection closed while it opens is dropped by its thread, and
/// a later connection on the same slot is its own.
#[test]
fn a_connection_closed_while_opening_is_let_go() {
    let (proxy, _server) = proxy(Proxying::Silent);
    let mut tcp = tcp(&proxy);
    tcp.connect(ConnectionId::Fetch, DESTINATION, 80, Security::Plain).unwrap();
    tcp.close(ConnectionId::Fetch);
    assert!(matches!(tcp.state(ConnectionId::Fetch), LinkState::Closed));
    assert!(!tcp.take_proxy_failure(), "a closed connection's failure is nobody's");
}

/// Finding F-62 (REQ-SEC-006): a name that resolves to this computer
/// opens no connection at all, so a server reached by such a name never
/// sees the handshake or a TLS hello naming whatever host the channel
/// chose; the engine's own check of the peer came only after both. A
/// local address named in the arguments is reached as before.
#[test]
fn a_name_resolving_to_this_computer_opens_no_connection() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut tcp = Tcp::new(Arc::new(|| {}), no_local());
    tcp.connect(ConnectionId::Fetch, "localhost", port, Security::Tls).unwrap();
    assert!(matches!(settled(&mut tcp, ConnectionId::Fetch), LinkState::Failed));
    assert!(matches!(listener.accept(), Err(error) if error.kind() == IoErrorKind::WouldBlock), "no connection reached the server");
    assert!(tcp.take_local_refusal(), "the refusal is told");
    assert!(!tcp.take_local_refusal(), "once");
    assert!(!tcp.take_proxy_failure());
    assert_eq!(tcp.take_certificate_refusal(), None, "no handshake was tried");

    let mut tcp = Tcp::new(Arc::new(|| {}), this_computer());
    tcp.connect(ConnectionId::Fetch, "localhost", port, Security::Plain).unwrap();
    assert!(matches!(settled(&mut tcp, ConnectionId::Fetch), LinkState::Open(IpAddress::V4([127, 0, 0, 1]))));
    assert!(!tcp.take_local_refusal());
}

/// The browser's DEC-7466 for a channel's own files: without the flag a
/// channel on this computer is not connected to; with it, what the list
/// names is, `all` and a range among them, and nothing else; and each
/// address of this computer or the local network asked is recorded for
/// the trusted core's log, as a page load, allowed or refused.
#[test]
fn a_page_load_reaches_this_computer_only_by_the_flags_list_and_each_is_recorded() {
    use protocol::local_access::{LocalAccess, LocalAccessRecord, LocalKind, LocalOutcome};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let record = |outcome| LocalAccessRecord { target: "127.0.0.1".into(), port, kind: LocalKind::PageLoad, outcome, unwritten: 0 };
    for (list, opens, outcome) in [
        (None, false, LocalOutcome::NoFlag),
        (Some("10.0.0.1,192.168.0.0/16"), false, LocalOutcome::NotListed),
        (Some("all"), true, LocalOutcome::Allowed),
        (Some("127.0.0.0/8"), true, LocalOutcome::Allowed),
        (Some("localhost"), true, LocalOutcome::Allowed),
    ] {
        let local = list.map(|list| LocalAccess::parse([list]).unwrap());
        let mut tcp = Tcp::new(Arc::new(|| {}), LocalReach::new(local.as_ref()));
        tcp.connect(ConnectionId::Fetch, "127.0.0.1", port, Security::Plain).unwrap();
        let state = settled(&mut tcp, ConnectionId::Fetch);
        assert_eq!(matches!(state, LinkState::Open(_)), opens, "{list:?}: {state:?}");
        assert_eq!(tcp.take_local_refusal(), !opens, "{list:?}");
        assert_eq!(tcp.local_reach().take_records(), [record(outcome)], "{list:?}");
        assert!(tcp.local_reach().take_records().is_empty(), "each once");
    }
    // A public address is not the flag's, and not recorded.
    let reach = LocalReach::new(None);
    assert!(reach.judged("8.8.8.8:53".parse().unwrap()).is_reached());
    assert_eq!(reach.take_records(), []);
}

/// DEC-7466 item 4: a tab's records are bounded between two times the loop
/// sends them; past the bound they are counted, and the count goes with
/// the next record.
#[test]
fn the_records_a_tab_holds_are_bounded_and_counted() {
    let reach = LocalReach::new(None);
    let target: SocketAddr = "127.0.0.1:80".parse().unwrap();
    for _ in 0..MAX_PENDING_LOCAL_RECORDS + 5 {
        assert!(!reach.judged(target).is_reached());
    }
    let held = reach.take_records();
    assert_eq!(held.len(), MAX_PENDING_LOCAL_RECORDS);
    assert!(held.iter().all(|record| record.unwritten == 0));
    assert!(!reach.judged(target).is_reached());
    assert_eq!(reach.take_records()[0].unwritten, 5, "the five not held are counted");
}

/// How often the dripping proxy sends its next byte: well inside the
/// connect limit, so a timeout per read never fires.
const DRIP: Duration = Duration::from_millis(500);

/// A proxy on this computer that takes the request for a tunnel, then
/// answers one byte at a time, never finishing, until the connect limit
/// and more have passed or the browser's end of the connection closes;
/// it returns how long after accepting it saw that end, if it did.
fn dripping_proxy() -> (Proxy, std::thread::JoinHandle<Option<Duration>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        let accepted = Instant::now();
        socket.set_read_timeout(Some(DRIP)).unwrap();
        let mut byte = [0_u8; 1];
        let mut asked = Vec::new();
        while !asked.ends_with(b"\r\n\r\n") && socket.read(&mut byte).unwrap() == 1 {
            asked.push(byte[0]);
        }
        let answer = b"HTTP/1.1 200 Connection established, slowly".iter().cycle();
        for &next in answer {
            if accepted.elapsed() > CONNECT_DEADLINE + Duration::from_secs(3) || socket.write_all(&[next]).is_err() {
                return None;
            }
            match socket.read(&mut byte) {
                Ok(0) => return Some(accepted.elapsed()),
                Ok(_) => {}
                Err(error) if matches!(error.kind(), IoErrorKind::WouldBlock | IoErrorKind::TimedOut) => {}
                Err(_) => return Some(accepted.elapsed()),
            }
        }
        None
    });
    (Proxy::parse(&format!("http://127.0.0.1:{port}")).unwrap(), handle)
}

/// Finding F-63: the whole opening of a connection is held to one
/// deadline, the engine's connect limit, however its server or proxy
/// spaces its bytes. Before this, every read had the limit afresh, so a
/// proxy answering a byte at a time held the connection's thread, its
/// socket and its buffer for as long as it went on.
#[test]
fn a_proxy_answering_a_byte_at_a_time_fails_within_the_deadline() {
    let (proxy, server) = dripping_proxy();
    let mut tcp = tcp(&proxy);
    let started = Instant::now();
    tcp.connect(ConnectionId::Fetch, DESTINATION, 80, Security::Plain).unwrap();
    assert!(matches!(settled(&mut tcp, ConnectionId::Fetch), LinkState::Failed), "still opening after {:?}", started.elapsed());
    assert!(started.elapsed() < CONNECT_DEADLINE + Duration::from_secs(1), "{:?}", started.elapsed());
    assert!(tcp.take_proxy_failure());
    drop(server.join());
}

/// Finding F-63: closing a connection that is still opening shuts its
/// socket, so its thread ends at once rather than when the opening
/// would have ended. Before this, `close` reached only an open
/// connection, and the thread went on with the server or proxy.
#[test]
fn closing_a_connection_while_it_opens_ends_its_thread() {
    let (proxy, server) = dripping_proxy();
    let wake: Wake = Arc::new(|| {});
    let mut tcp = Tcp::new(Arc::clone(&wake), proxied(&proxy));
    tcp.connect(ConnectionId::Fetch, DESTINATION, 80, Security::Plain).unwrap();
    // Long enough for the request for a tunnel to be sent and answered in part.
    std::thread::sleep(DRIP * 2);
    assert!(matches!(tcp.state(ConnectionId::Fetch), LinkState::Connecting));
    let closed = Instant::now();
    tcp.close(ConnectionId::Fetch);
    // The thread holds its own handle to the wake until it ends.
    while Arc::strong_count(&wake) > 2 && closed.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(Arc::strong_count(&wake), 2, "the connection's thread ended: {:?} after the close", closed.elapsed());
    assert!(closed.elapsed() < Duration::from_secs(1), "{:?}", closed.elapsed());
    assert!(server.join().unwrap().is_some(), "the proxy saw the connection end");
}

/// REQ-RCH-035 (requirement 18.31): a socket the network does not drain
/// never holds the loop up; once what it has not written reaches the
/// engine's bound the agent is told, and told again, the loop woken, when
/// it falls under; nothing given is lost or reordered.
#[test]
fn a_stalled_socket_is_told_behind_then_drained_and_holds_nothing_up() {
    use neoteletext_web::consts::PUSH_UNSENT_BOUND;
    use neoteletext_web::port::{NetInput, NetOutput, Pump};
    use std::sync::atomic::{AtomicUsize, Ordering};
    // Far more than any operating system buffers on a connection to
    // itself, so a socket that never stalls fails the test.
    const MOST: usize = 256 * 1024 * 1024;
    const CHUNK: usize = 16 * 1024;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (drain, stalled) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        stalled.recv().unwrap();
        let mut received = Vec::new();
        let _ = socket.read_to_end(&mut received);
        received
    });
    let wakes = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&wakes);
    let mut pump = Pump::new(Tcp::new(
        Arc::new(move || {
            counted.fetch_add(1, Ordering::SeqCst);
        }),
        this_computer(),
    ));
    pump.execute(NetOutput::Connect { connection: ConnectionId::Push, host: "127.0.0.1", port, security: Security::Plain });
    let mut buffer = [0_u8; 64];
    let started = Instant::now();
    while !matches!(pump.poll(ConnectionId::Push, &mut buffer), Some(NetInput::Connected(..))) {
        assert!(started.elapsed() < CONNECT_DEADLINE, "connects");
        std::thread::sleep(Duration::from_millis(1));
    }
    // The server reads nothing: the sends fill the operating system's
    // buffers, then wait in the writer thread, and none holds the loop.
    let mut sent = Vec::new();
    let mut piece = 0_u8;
    while pump.transport.unsent(ConnectionId::Push) <= 2 * CHUNK {
        assert!(sent.len() < MOST, "the socket never stalled");
        piece = piece.wrapping_add(1);
        let chunk = vec![piece; CHUNK];
        let before = Instant::now();
        pump.execute(NetOutput::Send(ConnectionId::Push, &chunk));
        assert!(before.elapsed() < Duration::from_millis(500), "a send never waits on the network");
        sent.extend_from_slice(&chunk);
    }
    match pump.poll(ConnectionId::Push, &mut buffer) {
        Some(NetInput::Unsent(ConnectionId::Push, unsent)) => assert!(unsent >= PUSH_UNSENT_BOUND, "{unsent}"),
        _ => panic!("the agent is told the socket is behind"),
    }
    assert!(pump.poll(ConnectionId::Push, &mut buffer).is_none(), "and told once");
    let woken = wakes.load(Ordering::SeqCst);
    drain.send(()).unwrap();
    let started = Instant::now();
    loop {
        if let Some(NetInput::Unsent(ConnectionId::Push, unsent)) = pump.poll(ConnectionId::Push, &mut buffer) {
            assert!(unsent < PUSH_UNSENT_BOUND, "{unsent}");
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(10), "the socket drains");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(wakes.load(Ordering::SeqCst) > woken, "the loop is woken when it falls under the bound");
    while pump.transport.unsent(ConnectionId::Push) > 0 {
        assert!(started.elapsed() < Duration::from_secs(10), "everything is written");
        std::thread::sleep(Duration::from_millis(1));
    }
    pump.execute(NetOutput::Close(ConnectionId::Push));
    assert!(server.join().unwrap() == sent, "every byte, in order");
}

/// REQ-RCH-014 (requirement 18.33): every connection shares one TLS
/// configuration, so a reconnection to a server resumes the last session
/// with it, and no early data is sent, though the server would take it.
#[test]
fn a_reconnection_resumes_the_tls_session_and_sends_no_early_data() {
    const CONNECTIONS: usize = 2;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
    // A certificate for `localhost` made for this test alone, valid to
    // 2126, and its key.
    let certificate = CertificateDer::from(include_bytes!("testdata/localhost-certificate.der").to_vec());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(include_bytes!("testdata/localhost-key.der").to_vec()));
    let mut server_config = rustls::ServerConfig::builder().with_no_client_auth().with_single_cert(vec![certificate.clone()], key).unwrap();
    server_config.max_early_data_size = 16 * 1024;
    let server_config = Arc::new(server_config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        (0..CONNECTIONS)
            .map(|_| {
                let (mut socket, _) = listener.accept().unwrap();
                let mut connection = rustls::ServerConnection::new(Arc::clone(&server_config)).unwrap();
                while connection.is_handshaking() {
                    connection.complete_io(&mut socket).unwrap();
                }
                let early = connection.early_data().is_some();
                // The client's first message comes after its Finished, so
                // once it is read the session tickets go before the answer
                // (TLS 1.3's server may otherwise answer before them).
                let mut asked = [0_u8; 4];
                let mut taken = 0;
                while taken < asked.len() {
                    connection.complete_io(&mut socket).unwrap();
                    taken += connection
                        .reader()
                        .read(&mut asked[taken..])
                        .or_else(|error| if error.kind() == IoErrorKind::WouldBlock { Ok(0) } else { Err(error) })
                        .unwrap();
                }
                assert_eq!(&asked, b"ping");
                connection.writer().write_all(b"hello").unwrap();
                while connection.wants_write() {
                    connection.complete_io(&mut socket).unwrap();
                }
                // Until the client closes.
                let mut rest = [0_u8; 64];
                let _ = socket.read(&mut rest);
                (connection.handshake_kind(), early)
            })
            .collect::<Vec<_>>()
    });
    let mut roots = rustls::RootCertStore::empty();
    roots.add(certificate).unwrap();
    let mut tcp = Tcp::with_roots(roots, Arc::new(|| {}), this_computer());
    assert!(!tcp.tls.enable_early_data, "no 0-RTT: an input message could be replayed");
    for _ in 0..CONNECTIONS {
        tcp.connect(ConnectionId::Push, "localhost", port, Security::Tls).unwrap();
        assert!(matches!(settled(&mut tcp, ConnectionId::Push), LinkState::Open(_)));
        tcp.send(ConnectionId::Push, b"ping").unwrap();
        // The answer is read, and with it the server's session tickets.
        let started = Instant::now();
        let mut buffer = [0_u8; 64];
        loop {
            match tcp.receive(ConnectionId::Push, &mut buffer).unwrap() {
                Received::Data(count) => {
                    assert_eq!(&buffer[..count], b"hello");
                    break;
                }
                Received::Nothing if started.elapsed() < Duration::from_secs(5) => std::thread::sleep(Duration::from_millis(1)),
                other => panic!("no answer: {other:?}"),
            }
        }
        tcp.close(ConnectionId::Push);
    }
    assert_eq!(server.join().unwrap(), [(Some(rustls::HandshakeKind::Full), false), (Some(rustls::HandshakeKind::Resumed), false)]);
}

/// REQ-6989 item 2, the engine's REQ-SEC-006, finding F-62: the shared
/// HTTP/3 connection is held to the rule of a TCP connection. A name that
/// leads only to this computer, which the channel may not reach, gets no
/// QUIC connection and no datagram, and the tab is told no stream is
/// available.
#[test]
fn the_shared_connection_reaches_no_address_the_channel_may_not() {
    let shared = Shared::new(mozilla_roots()).unwrap();
    let request = PushRequest {
        host: String::from("localhost"),
        port: 443,
        authority: b"localhost".to_vec(),
        path: String::from("/ch/push"),
        subprotocol: String::from(neoteletext_web::consts::PUSH_SUBPROTOCOL),
        user_agent: b"test".to_vec(),
    };
    let wake: Wake = Arc::new(|| {});
    let Err(why) = shared.open(&request, Instant::now() + Duration::from_secs(5), &wake, &no_local()) else { panic!("a stream to this computer") };
    assert!(why.contains("refused before any lookup"), "{why}");
    assert_eq!(shared.connections_made(), 0, "no connection was started");
    assert!(shared.usable(), "an address refused is no failure of UDP to remember");
}

/// REQ-6989 item 1, requirement 19.10: a transport with a proxy has no
/// shared connection, whatever it is given, so nothing goes direct.
#[test]
fn a_transport_with_a_proxy_shares_no_connection() {
    let shared = Shared::new(mozilla_roots());
    assert!(Tcp::new(Arc::new(|| {}), this_computer()).sharing(shared.clone()).streams_usable());
    let (proxy, _server) = proxy(Proxying::HttpAllows);
    assert!(
        !Tcp::new(Arc::new(|| {}), LocalReach::through(Gateway::new(Some(&LocalAccess::parse(["localhost"]).unwrap()), Some(&proxy))))
            .sharing(shared)
            .streams_usable()
    );
    assert!(!Tcp::new(Arc::new(|| {}), this_computer()).streams_usable(), "nor one given none");
}

/// A clock a test moves by hand, for the shared connection's remembered
/// failure.
fn hand_clock() -> (Arc<Mutex<Instant>>, shared::Clock) {
    let now = Arc::new(Mutex::new(Instant::now()));
    let read = Arc::clone(&now);
    (now, Arc::new(move || *read.lock().unwrap()))
}

/// A push stream's request to a port of this computer on which nothing
/// listens over UDP, so that its QUIC connection is refused at once.
fn request_to_nothing() -> PushRequest {
    #[expect(clippy::disallowed_methods, reason = "network: a test takes a free UDP port of this computer, and sends nothing")]
    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port();
    drop(socket);
    PushRequest {
        host: String::from("127.0.0.1"),
        port,
        authority: format!("127.0.0.1:{port}").into_bytes(),
        path: String::from("/ch/push"),
        subprotocol: String::from(neoteletext_web::consts::PUSH_SUBPROTOCOL),
        user_agent: b"test".to_vec(),
    }
}

/// How long a refused QUIC connection is given to be found refused.
const REFUSED_WITHIN: Duration = Duration::from_secs(5);

/// REQ-6989 item 5, DEC-6990 item 5: a shared connection that could not be
/// made is not tried again for `HTTP3_RETRY_AFTER`, five minutes, and is
/// tried again from that moment: one second before it, a stream is still
/// refused without a datagram sent; at it, streams are usable again.
#[test]
fn a_remembered_failure_ends_five_minutes_after_it() {
    assert_eq!(shared::HTTP3_RETRY_AFTER, Duration::from_mins(5), "REQ-6989 item 5's figure");
    let (now, clock) = hand_clock();
    let shared = Shared::timed_by(mozilla_roots(), clock).unwrap();
    let request = request_to_nothing();
    let wake: Wake = Arc::new(|| {});
    let failed_at = *now.lock().unwrap();
    let Err(why) = shared.open(&request, Instant::now() + REFUSED_WITHIN, &wake, &this_computer()) else { panic!("a stream from nothing") };
    assert!(why.contains("no QUIC connection was made in time"), "{why}");
    assert_eq!(shared.connections_made(), 1);
    assert!(!shared.usable(), "remembered at once");
    *now.lock().unwrap() = (failed_at + shared::HTTP3_RETRY_AFTER).checked_sub(Duration::from_secs(1)).unwrap();
    assert!(!shared.usable(), "still remembered a second before the end");
    let Err(why) = shared.open(&request, Instant::now() + REFUSED_WITHIN, &wake, &this_computer()) else { panic!("a stream from nothing") };
    assert!(why.contains("not yet tried again"), "{why}");
    assert_eq!(shared.connections_made(), 1, "no connection tried while it is remembered");
    *now.lock().unwrap() = failed_at + shared::HTTP3_RETRY_AFTER;
    assert!(shared.usable(), "forgotten at the end");
    let Err(_) = shared.open(&request, Instant::now() + REFUSED_WITHIN, &wake, &this_computer()) else { panic!("a stream from nothing") };
    assert_eq!(shared.connections_made(), 2, "tried again once forgotten");
}

/// REQ-6989 item 5: when the tab's own TCP connection fails after its
/// stream did, the server is not reached at all, which says nothing of the
/// path's UDP, so the failure remembered is forgotten and the next push
/// connection may be a stream again; a stream's failure alone is kept.
#[test]
fn a_failure_is_forgotten_when_the_tabs_tcp_connection_fails_too() {
    let (_now, clock) = hand_clock();
    let shared = Shared::timed_by(mozilla_roots(), clock);
    let mut tcp = Tcp::new(Arc::new(|| {}), this_computer()).sharing(shared);
    let request = request_to_nothing();
    let port = request.port;
    tcp.ask_stream(request);
    tcp.connect(ConnectionId::Push, "127.0.0.1", port, Security::Tls).unwrap();
    assert!(matches!(settled(&mut tcp, ConnectionId::Push), LinkState::Failed));
    let why = tcp.push_failed().expect("the stream's failure is told");
    assert!(why.contains("no QUIC connection was made in time"), "{why}");
    assert!(!tcp.streams_usable(), "the stream's failure is remembered");
    // The tab's own connection, to a TCP port nothing listens on.
    let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    tcp.connect(ConnectionId::Push, "127.0.0.1", closed, Security::Plain).unwrap();
    assert!(matches!(settled(&mut tcp, ConnectionId::Push), LinkState::Failed));
    assert_eq!(tcp.push_failed(), None, "no stream was asked for");
    assert!(tcp.streams_usable(), "forgotten: TCP failed too");
}

/// A connect step that connects nothing and records each address it is
/// asked for: it stands where the engine's `SystemConnector` is, and the
/// broker's connector will be.
#[derive(Default)]
struct RecordingStep {
    asked: Mutex<Vec<String>>,
}

impl Connector for RecordingStep {
    fn connect_tcp(&self, host: &str, _: u16, _: Purpose) -> Result<Reached, ReachError> {
        self.asked.lock().unwrap().push(host.to_owned());
        Err(ReachError::NoAddress { host: host.to_owned() })
    }

    fn connect_udp(&self, host: &str, _: u16, _: Purpose) -> Result<(UdpSocket, SocketAddr), ReachError> {
        self.asked.lock().unwrap().push(host.to_owned());
        Err(ReachError::NoAddress { host: host.to_owned() })
    }
}

/// DEC-7470 item 1 (TODO-7497): a tab's connection is made by the
/// gateway's one connect step, given the address the front checked; an
/// address the rule refuses never reaches the step. On the code before
/// there was no step: the transport connected by itself.
#[test]
fn every_connection_is_made_by_the_gateways_one_connect_step() {
    let step = Arc::new(RecordingStep::default());
    let gateway = Gateway::with_step(Some(&LocalAccess::parse(["127.0.0.1"]).unwrap()), Arc::clone(&step) as Arc<dyn Connector>);
    let mut tcp = Tcp::new(Arc::new(|| {}), LocalReach::through(gateway));
    tcp.connect(ConnectionId::Fetch, "127.0.0.1", 9, Security::Plain).unwrap();
    assert!(matches!(settled(&mut tcp, ConnectionId::Fetch), LinkState::Failed));
    tcp.connect(ConnectionId::Push, "10.0.0.1", 9, Security::Plain).unwrap();
    assert!(matches!(settled(&mut tcp, ConnectionId::Push), LinkState::Failed));
    assert!(tcp.take_local_refusal(), "10.0.0.1 is not listed");
    assert_eq!(*step.asked.lock().unwrap(), ["127.0.0.1"], "the step was asked for the listed address alone");
}

/// DEC-637 version 4 item 3: the proxy's own address and port are reached
/// for the proxy's connections alone. Asked for as a destination, through
/// the proxy, they are judged as any address is, and without the flag
/// refused before anything connects; the gateway holds the address the
/// name resolved to at start.
#[test]
fn the_proxys_own_address_is_no_destination_without_the_flag() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let at = listener.local_addr().unwrap();
    let proxy = Proxy::parse(&format!("http://{at}")).unwrap();
    let reach = proxied(&proxy);
    assert_eq!(reach.gateway().proxy_address(), Some(at), "resolved at start");
    let mut tcp = Tcp::new(Arc::new(|| {}), reach);
    tcp.connect(ConnectionId::Fetch, "127.0.0.1", at.port(), Security::Plain).unwrap();
    assert!(matches!(settled(&mut tcp, ConnectionId::Fetch), LinkState::Failed));
    assert!(tcp.take_local_refusal(), "refused as local");
    assert!(matches!(listener.accept(), Err(error) if error.kind() == IoErrorKind::WouldBlock), "the proxy heard nothing");
}
