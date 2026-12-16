//! The broker's side of the connector channels (DEC-7502 items 3 to 6 and
//! 10): it reads each helper's requests, carries each out on a thread of
//! its own within the bounds, and hands the socket over. It never reads or
//! writes a byte on a socket it hands over.

use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs as _, UdpSocket};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use super::{Answer, MAX_CONNECT_REQUEST, Purpose, Refusal, Request, Transport, decode_request, encode_answer};
use crate::Process;
#[cfg(unix)]
use crate::unix::{ConnectorEnd, Handed};
#[cfg(windows)]
use crate::windows::{ConnectorEnd, Handed};

/// The longest the broker works on one request, from its reading to its
/// answer: the engine's connect limit (`DEFAULT_CONNECT_TIMEOUT_US`, 10
/// seconds), which this crate cannot name; the fetcher asserts the two
/// agree. A helper that stops waiting sooner closes a late answer's socket
/// unread.
pub const CONNECT_DEADLINE: Duration = Duration::from_secs(10);
/// The most requests one helper has under way at once: a page's few hosts,
/// and the web client's pool of connections, with room. Beyond it a
/// request is refused at once as busy.
pub const MAX_CONNECTS_UNDER_WAY: usize = 16;
/// The most requests under way in the broker, every helper together: each
/// is a thread, and a resolution that cannot be interrupted holds its
/// thread until the resolver gives up.
pub const MAX_BROKER_CONNECTS_UNDER_WAY: usize = 256;
/// REQ-7482's bound on the names one helper may have looked up: at most
/// this many names not looked up by it within [`LOOKUP_WINDOW`]. The
/// gateway in the helper holds the same bound as the first layer; here
/// the broker holds it for the helper, outside it.
pub const MAX_NEW_NAMES_PER_WINDOW: usize = 32;
/// REQ-7482's window.
pub const LOOKUP_WINDOW: Duration = Duration::from_secs(10);
/// The most lines the broker writes to its log of local access in one
/// [`BROKER_LOG_WINDOW`] (REQ-7477's bound for one partition, here for the
/// broker as a whole); the rest are counted, and the count written once
/// the window has passed.
pub const MAX_BROKER_LOG_LINES: usize = 50;
/// REQ-7477's window.
pub const BROKER_LOG_WINDOW: Duration = Duration::from_secs(10);

/// What the one rule says of one address (DEC-7502 item 4 d).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// Why it may not be connected to, if it may not.
    pub refusal: Option<Refusal>,
    /// Whether it is on this computer or the local network, so the attempt
    /// is logged (DEC-7466 item 4).
    pub local: bool,
}

/// The rule a helper's connections are judged by: the browser's own, which
/// the broker's caller supplies, so this crate holds no copy of it.
pub trait Judge: Send + Sync {
    /// Why `host`, a name, may not even be looked up: a local name while
    /// local access is off (DEC-7467 item 3).
    fn name(&self, host: &str) -> Option<Refusal>;
    /// What the rule says of `ip` for this helper.
    fn address(&self, ip: IpAddr) -> Verdict;
}

/// What one helper may connect to, from what the trusted core started it
/// with and the broker's own command line, never from the helper.
#[derive(Clone)]
pub struct Grant {
    /// Its rule.
    pub judge: Arc<dyn Judge>,
    /// The proxy it was started with: every connection goes through it,
    /// and none direct (requirement 19.10).
    pub proxy: Option<(String, u16)>,
    /// The one UDP port it may have a socket connected to (REQ-6981); none
    /// for every helper but a channel's fetcher that shares a connection.
    pub udp_port: Option<u16>,
    /// The one host and port it may reach, for the updater's pinned host.
    pub only: Option<(String, u16)>,
}

/// Requests under way in the broker.
static UNDER_WAY: AtomicUsize = AtomicUsize::new(0);

/// A place among a count, given back when dropped.
struct Slot(&'static AtomicUsize, Arc<AtomicUsize>);

impl Slot {
    /// A place, if fewer than the bounds are taken in the helper's count
    /// and in the broker's.
    fn take(own: &Arc<AtomicUsize>) -> Option<Self> {
        let taken = |count: &AtomicUsize, bound: usize| {
            count.try_update(Ordering::SeqCst, Ordering::SeqCst, |now| (now < bound).then(|| now.saturating_add(1))).is_ok()
        };
        if !taken(&UNDER_WAY, MAX_BROKER_CONNECTS_UNDER_WAY) {
            return None;
        }
        if !taken(own, MAX_CONNECTS_UNDER_WAY) {
            UNDER_WAY.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Self(&UNDER_WAY, Arc::clone(own)))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
        self.1.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The names a helper looked up in the current window (REQ-7482).
#[derive(Default)]
struct Names {
    looked_up: VecDeque<(Instant, String)>,
}

impl Names {
    /// Whether `host` may be looked up at `now`: looked up already in the
    /// window, or fewer than the bound of new names were.
    fn admit(&mut self, host: &str, now: Instant) -> bool {
        while self.looked_up.front().is_some_and(|(at, _)| now.saturating_duration_since(*at) >= LOOKUP_WINDOW) {
            self.looked_up.pop_front();
        }
        if self.looked_up.iter().any(|(_, name)| name.eq_ignore_ascii_case(host)) {
            return true;
        }
        if self.looked_up.len() >= MAX_NEW_NAMES_PER_WINDOW {
            return false;
        }
        self.looked_up.push_back((now, host.to_owned()));
        true
    }
}

/// The broker's log of local access (DEC-7466 item 4), bounded.
struct Log {
    since: Option<Instant>,
    written: usize,
    unwritten: usize,
}

static LOG: Mutex<Log> = Mutex::new(Log { since: None, written: 0, unwritten: 0 });

/// Writes `line` to the broker's own log, within [`MAX_BROKER_LOG_LINES`]
/// a window, counting what is not written.
fn log(line: &str) {
    let mut log = LOG.lock().unwrap_or_else(PoisonError::into_inner);
    let now = Instant::now();
    if log.since.is_none_or(|since| now.saturating_duration_since(since) >= BROKER_LOG_WINDOW) {
        if log.unwritten > 0 {
            eprintln!("neoteletext: {} local access requests were not logged", log.unwritten);
        }
        *log = Log { since: Some(now), written: 0, unwritten: 0 };
    }
    if log.written < MAX_BROKER_LOG_LINES {
        log.written = log.written.saturating_add(1);
        eprintln!("neoteletext: {line}");
        #[cfg(test)]
        tests::LOGGED.lock().unwrap_or_else(PoisonError::into_inner).push(line.to_owned());
    } else {
        log.unwritten = log.unwritten.saturating_add(1);
    }
}

/// Seconds since the Unix epoch, for the log's lines: the broker's own
/// clock, since no helper's is believed.
fn now_seconds() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// One helper's connections, served.
struct Served {
    name: String,
    grant: Grant,
    end: ConnectorEnd,
    under_way: Arc<AtomicUsize>,
    names: Mutex<Names>,
}

/// Serves the connector channel of the helper `process`, started as
/// `name`, by `grant`, on a thread of its own until the helper closes it
/// or breaks its protocol: the only way that helper reaches the network
/// (DEC-7502 item 1).
///
/// # Errors
/// When the helper has no connector channel.
pub fn serve_connector(process: &mut Process, name: &str, grant: Grant) -> io::Result<()> {
    let end = process.connector_side.take().ok_or_else(|| io::Error::other("the helper has no connector channel"))?;
    serve(end, name, grant);
    Ok(())
}

/// Serves `end` on a thread of its own, as [`serve_connector`] says.
pub(crate) fn serve(end: ConnectorEnd, name: &str, grant: Grant) {
    let served = Arc::new(Served { name: name.to_owned(), grant, end, under_way: Arc::new(AtomicUsize::new(0)), names: Mutex::new(Names::default()) });
    std::thread::spawn(move || {
        let mut reader = match served.end.reader() {
            Ok(reader) => reader,
            Err(error) => return log(&format!("the {}'s connector channel cannot be read: {error}", served.name)),
        };
        while let Ok((kind, payload)) = reader.read_frame(MAX_CONNECT_REQUEST) {
            let request = match decode_request(kind, &payload) {
                Ok(request) => request,
                Err(error) => {
                    // The helper then has no network at all.
                    log(&format!("the {} broke the connector's protocol and its channel is closed: {error}", served.name));
                    break;
                }
            };
            let Some(slot) = Slot::take(&served.under_way) else {
                answer(&served, Answer::Refused { id: request.id, refusal: Refusal::Busy }, None);
                continue;
            };
            let served = Arc::clone(&served);
            std::thread::spawn(move || {
                let id = request.id;
                if request.purpose == Purpose::Lookup {
                    match look_up(&served, &request) {
                        Ok(addresses) => answer(&served, Answer::Resolved { id, addresses }, None),
                        Err(refusal) => answer(&served, Answer::Refused { id, refusal }, None),
                    }
                } else {
                    match carry_out(&served, &request) {
                        Ok((handed, peer, destination)) => answer(&served, Answer::Connected { id, peer, destination, socket_info: Vec::new() }, Some(handed)),
                        Err(refusal) => answer(&served, Answer::Refused { id, refusal }, None),
                    }
                }
                drop(slot);
            });
        }
    });
}

/// Writes `answer`, with the socket `handed` passed over, and closes the
/// broker's copy of the socket.
#[cfg_attr(not(windows), allow(clippy::needless_pass_by_value, reason = "consumed on Windows, where the socket's description is written into it"))]
fn answer(served: &Served, answer: Answer, handed: Option<Handed>) {
    // On Windows the socket travels as its description for the helper's
    // process, written into the answer.
    #[cfg(windows)]
    let answer = match (answer, &handed) {
        (Answer::Connected { id, peer, destination, .. }, Some(socket)) => match served.end.describe(socket) {
            Ok(socket_info) => Answer::Connected { id, peer, destination, socket_info },
            Err(error) => {
                log(&format!("a socket could not be shared with the {}: {error}", served.name));
                Answer::Refused { id, refusal: Refusal::Unreachable }
            }
        },
        (answer, _) => answer,
    };
    let sent = encode_answer(&answer).and_then(|bytes| served.end.send(&bytes, handed.as_ref()));
    if let Err(error) = sent {
        log(&format!("an answer to the {} could not be sent: {error}", served.name));
    }
    // The broker keeps no socket it handed over (DEC-7502 item 10).
    drop(handed);
}

/// The time left until `until`, if any.
fn left(until: Instant) -> Result<Duration, Refusal> {
    let left = until.saturating_duration_since(Instant::now());
    if left.is_zero() { Err(Refusal::TimedOut) } else { Ok(left) }
}

/// The addresses `host` resolves to, through the system resolver, by
/// `until`: on a thread of its own, which the resolver may hold past the
/// deadline, since it cannot be interrupted; its place among the requests
/// under way is held until the request's thread ends.
fn resolve(host: &str, port: u16, until: Instant) -> Result<Vec<SocketAddr>, Refusal> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let (resolved, outcome) = mpsc::sync_channel(1);
    let name = host.to_owned();
    std::thread::spawn(move || {
        #[expect(clippy::disallowed_methods, reason = "network: the broker's one call to the system resolver, for a name the rule judged (DEC-7502 item 4 c)")]
        let answer = (name.as_str(), port).to_socket_addrs();
        let _ = resolved.send(answer.map(Iterator::collect::<Vec<_>>));
    });
    match outcome.recv_timeout(left(until)?) {
        Ok(Ok(addresses)) if !addresses.is_empty() => Ok(addresses),
        Ok(_) | Err(mpsc::RecvTimeoutError::Disconnected) => Err(Refusal::NoSuchName),
        Err(mpsc::RecvTimeoutError::Timeout) => Err(Refusal::TimedOut),
    }
}

/// The addresses of the configured proxy at `host` and `port`, in the
/// order the broker tries them as that proxy: its one way of resolving the
/// proxy, for its proxy connections and for the address the core shows
/// and starts its helpers with (DEC-637 version 4 item 3), so the two
/// cannot differ. The proxy's name is not judged by the rule: its own
/// address is allowed, for proxy connections alone, wherever it is.
fn proxy_addresses(host: &str, port: u16, until: Instant) -> Result<Vec<SocketAddr>, Refusal> {
    resolve(host, port, until)
}

/// The first address the configured proxy at `host` and `port` resolves
/// to, which the broker's proxy connections try first, for the trusted
/// core, which has no network of its own (DEC-7469): or why not, in words
/// for the settings panel.
///
/// # Errors
/// When the name has no address, or is not resolved by
/// [`CONNECT_DEADLINE`].
pub(crate) fn proxy_address(host: &str, port: u16) -> Result<SocketAddr, String> {
    let until = Instant::now().checked_add(CONNECT_DEADLINE).ok_or("no deadline")?;
    match proxy_addresses(host, port, until) {
        Ok(addresses) => addresses.first().copied().ok_or_else(|| format!("{host} has no address")),
        Err(Refusal::TimedOut) => Err(format!("{host} was not resolved in time")),
        Err(_) => Err(format!("{host} has no address")),
    }
}

/// Logs one attempt that touched this computer or the local network.
fn log_attempt(served: &Served, request: &Request, address: Option<SocketAddr>, outcome: Result<(), Refusal>) {
    let transport = match request.transport {
        Transport::Tcp => "TCP",
        Transport::Udp => "UDP",
    };
    let target = address.map_or_else(|| format!("{}:{}", request.host, request.port), |address| format!("{} ({address})", request.host));
    let outcome = match outcome {
        Ok(()) => String::from("allowed"),
        Err(refusal) => format!("refused: {refusal}"),
    };
    log(&format!("local access at {}: the {} asked {transport} to {target}, {outcome}", now_seconds(), served.name));
}

/// Whether the broker hands a fetcher a UDP socket for its channel's
/// shared HTTP/3 connection (REQ-6981). Not on Windows (TODO-7525, its
/// decision): Winsock lets `sendto` on a connected datagram socket name
/// another destination, and the app container's firewall does not hold a
/// socket the unconfined broker made, so a compromised fetcher could send
/// datagrams anywhere through it (measured in the Windows virtual machine
/// on 3 December 2026). Without it the fetcher's channel connection is
/// made over TCP, as with connection sharing off (REQ-6982).
pub const HANDS_UDP: bool = !cfg!(windows);

/// Whether this helper may ask for this kind of connection at all.
fn permitted(grant: &Grant, request: &Request) -> bool {
    let kind = match (request.transport, request.purpose) {
        // UDP goes direct to its channel's own port alone, never with a
        // proxy (REQ-6981, REQ-6982).
        (Transport::Udp, Purpose::Direct) => HANDS_UDP && grant.proxy.is_none() && grant.udp_port == Some(request.port),
        // No UDP through a proxy, and a lookup is of no transport.
        (Transport::Udp, Purpose::Proxy | Purpose::Lookup) => false,
        // With a proxy nothing goes direct (requirement 19.10).
        (Transport::Tcp, Purpose::Direct) => grant.proxy.is_none(),
        (Transport::Tcp, Purpose::Proxy) => grant.proxy.is_some(),
        // A lookup connects nothing; through a proxy the destination is
        // resolved here too (DEC-637 version 4 item 2).
        (Transport::Tcp, Purpose::Lookup) => true,
    };
    kind && grant.only.as_ref().is_none_or(|(host, port)| host.eq_ignore_ascii_case(&request.host) && *port == request.port)
}

/// The name of a lookup's request, judged before any lookup and bounded as
/// a connection's is, and resolved through the system resolver: the
/// addresses for the process's own judging, at most
/// [`super::MAX_RESOLVED_ADDRESSES`].
fn look_up(served: &Served, request: &Request) -> Result<Vec<SocketAddr>, Refusal> {
    let until = Instant::now().checked_add(CONNECT_DEADLINE).ok_or(Refusal::TimedOut)?;
    if !permitted(&served.grant, request) {
        return Err(Refusal::NotThisHelpers);
    }
    if request.host.parse::<IpAddr>().is_err() {
        if let Some(refusal) = served.grant.judge.name(&request.host) {
            log_attempt(served, request, None, Err(refusal));
            return Err(refusal);
        }
        if !served.names.lock().unwrap_or_else(PoisonError::into_inner).admit(&request.host, Instant::now()) {
            return Err(Refusal::Busy);
        }
    }
    let mut addresses = resolve(&request.host, request.port, until)?;
    addresses.truncate(super::MAX_RESOLVED_ADDRESSES);
    Ok(addresses)
}

/// Carries out one request: the steps of DEC-7502 items 4 and 5.
fn carry_out(served: &Served, request: &Request) -> Result<(Handed, SocketAddr, Option<SocketAddr>), Refusal> {
    let until = Instant::now().checked_add(CONNECT_DEADLINE).ok_or(Refusal::TimedOut)?;
    let grant = &served.grant;
    if !permitted(grant, request) {
        log(&format!("the {} asked for a connection it may not have, to {}:{}", served.name, request.host, request.port));
        return Err(Refusal::NotThisHelpers);
    }
    let literal = request.host.parse::<IpAddr>().is_ok();
    if !literal {
        if let Some(refusal) = grant.judge.name(&request.host) {
            log_attempt(served, request, None, Err(refusal));
            return Err(refusal);
        }
        if !served.names.lock().unwrap_or_else(PoisonError::into_inner).admit(&request.host, Instant::now()) {
            return Err(Refusal::Busy);
        }
    }
    let addresses = resolve(&request.host, request.port, until)?;
    if request.purpose == Purpose::Proxy {
        // DEC-637 version 4 item 2: refused if any address it gets is.
        for address in &addresses {
            let verdict = grant.judge.address(address.ip());
            if verdict.local {
                log_attempt(served, request, Some(*address), verdict.refusal.map_or(Ok(()), Err));
            }
            if let Some(refusal) = verdict.refusal {
                return Err(refusal);
            }
        }
        let destination = addresses.first().copied().ok_or(Refusal::NoSuchName)?;
        // Item 3: the configured proxy's own address and port, for proxy
        // connections alone, wherever it is.
        let (proxy_host, proxy_port) = grant.proxy.as_ref().ok_or(Refusal::NotThisHelpers)?;
        for proxy in proxy_addresses(proxy_host, *proxy_port, until).map_err(|_| Refusal::Unreachable)? {
            #[expect(
                clippy::disallowed_methods,
                reason = "network: the broker connects the configured proxy's own address, for proxy connections alone (DEC-637 version 4 item 3)"
            )]
            let connected = TcpStream::connect_timeout(&proxy, left(until)?);
            if let Ok(socket) = connected {
                return Ok((Handed::Tcp(socket), proxy, Some(destination)));
            }
        }
        return Err(Refusal::Unreachable);
    }
    let mut refused = None;
    for address in addresses {
        let verdict = grant.judge.address(address.ip());
        if let Some(refusal) = verdict.refusal {
            if verdict.local {
                log_attempt(served, request, Some(address), Err(refusal));
            }
            refused.get_or_insert(refusal);
            continue;
        }
        let Ok((handed, peer)) = connect(request.transport, address, left(until)?) else { continue };
        // The peer reached is judged as the address asked was (REQ-7480).
        let after = grant.judge.address(peer.ip());
        if verdict.local || after.local {
            log_attempt(served, request, Some(peer), after.refusal.map_or(Ok(()), Err));
        }
        if let Some(refusal) = after.refusal {
            return Err(refusal);
        }
        return Ok((handed, peer, None));
    }
    Err(refused.unwrap_or(if Instant::now() >= until { Refusal::TimedOut } else { Refusal::Unreachable }))
}

/// A socket connected to `address`, and the peer it reached.
fn connect(transport: Transport, address: SocketAddr, wait: Duration) -> io::Result<(Handed, SocketAddr)> {
    match transport {
        Transport::Tcp => {
            #[expect(clippy::disallowed_methods, reason = "network: the broker connects an address the rule allowed, for a network helper (DEC-7502 item 4 e)")]
            let socket = TcpStream::connect_timeout(&address, wait)?;
            let peer = socket.peer_addr()?;
            Ok((Handed::Tcp(socket), peer))
        }
        Transport::Udp => {
            let local: SocketAddr = if address.is_ipv4() { (std::net::Ipv4Addr::UNSPECIFIED, 0).into() } else { (std::net::Ipv6Addr::UNSPECIFIED, 0).into() };
            #[expect(clippy::disallowed_methods, reason = "network: the broker binds the UDP socket it connects for a network helper (DEC-7502 item 4 e)")]
            let socket = UdpSocket::bind(local)?;
            // The kernel then takes datagrams from this peer alone, and
            // the helper cannot point it elsewhere (DEC-7502 item 8).
            #[expect(clippy::disallowed_methods, reason = "network: the broker connects that UDP socket to an address the rule allowed (DEC-7502 item 4 e)")]
            socket.connect(address)?;
            let peer = socket.peer_addr()?;
            Ok((Handed::Udp(socket), peer))
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::arithmetic_side_effects, reason = "a test")]
#[allow(clippy::disallowed_methods, reason = "network: the broker's tests' listeners, servers and direct connections on this computer")]
pub(crate) mod tests {
    use super::*;
    /// Every line the broker's log wrote in this test process.
    pub(crate) static LOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// The broker and a helper over a real pair, on Linux and macOS.
    #[cfg(unix)]
    mod handing {
        use super::super::*;
        use super::LOGGED;
        use std::io::{Read as _, Write as _};

        fn logged(containing: &str) -> bool {
            LOGGED.lock().unwrap().iter().any(|line| line.contains(containing))
        }

        /// A rule that allows exactly the loopback addresses listed, as
        /// `--allow-local-ips` would, and refuses every other local one.
        struct Listed(Vec<IpAddr>);
        impl Judge for Listed {
            fn name(&self, host: &str) -> Option<Refusal> {
                (host == "printer.local").then_some(Refusal::LocalName)
            }
            fn address(&self, ip: IpAddr) -> Verdict {
                let local = ip.is_loopback();
                let refusal = (local && !self.0.contains(&ip)).then_some(if self.0.is_empty() { Refusal::LocalRefused } else { Refusal::NotListed });
                Verdict { refusal, local }
            }
        }

        /// A connector served by a broker's end of a pair, with `grant`.
        fn served(grant: Grant) -> crate::broker::connect::Connector {
            let (broker, helper) = std::os::unix::net::UnixStream::pair().unwrap();
            serve(ConnectorEnd::new(broker), "test fetcher", grant);
            crate::broker::connect::client::over(helper).unwrap()
        }

        fn until() -> Instant {
            Instant::now() + Duration::from_secs(5)
        }

        fn listed(addresses: &[&str], udp_port: Option<u16>) -> Grant {
            Grant { judge: Arc::new(Listed(addresses.iter().map(|text| text.parse().unwrap()).collect())), proxy: None, udp_port, only: None }
        }

        /// REQ-7489, DEC-7502 items 4 and 6: without the flag a local address
        /// is refused by the broker, and the attempt is logged there; with the
        /// address allowed, the broker connects and the helper holds a socket
        /// that reaches the listener. On the code before the broker made no
        /// connection at all.
        #[test]
        fn the_broker_connects_only_where_the_rule_allows_and_logs_local_access() {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let refusing = served(listed(&[], None));
            match refusing.tcp("127.0.0.1", port, until()) {
                Err(crate::broker::connect::Failed::Refused(Refusal::LocalRefused)) => {}
                other => panic!("refused without the flag: {other:?}"),
            }
            assert!(logged(&format!("asked TCP to 127.0.0.1 (127.0.0.1:{port}), refused")), "{:?}", LOGGED.lock().unwrap());
            let allowing = served(listed(&["127.0.0.1"], None));
            let (mut socket, peer) = allowing.tcp("127.0.0.1", port, until()).unwrap();
            assert_eq!(peer, listener.local_addr().unwrap());
            let (mut accepted, _) = listener.accept().unwrap();
            socket.write_all(b"ping").unwrap();
            let mut got = [0_u8; 4];
            accepted.read_exact(&mut got).unwrap();
            assert_eq!(&got, b"ping");
            assert!(logged(&format!("asked TCP to 127.0.0.1 (127.0.0.1:{port}), allowed")));
        }

        /// DNS rebinding through the broker (REQ-7480): the helper names a host,
        /// never an address it resolved, and the broker judges what the name
        /// resolves to for it now. `localhost` resolves to this computer, which
        /// is refused, whatever the helper believed it to be; a local name is
        /// refused before any lookup.
        #[test]
        fn a_name_is_judged_by_what_the_broker_resolves_it_to() {
            let connector = served(listed(&[], None));
            match connector.tcp("localhost", 9, until()) {
                Err(crate::broker::connect::Failed::Refused(Refusal::LocalRefused)) => {}
                other => panic!("{other:?}"),
            }
            match connector.tcp("printer.local", 9, until()) {
                Err(crate::broker::connect::Failed::Refused(Refusal::LocalName)) => {}
                other => panic!("{other:?}"),
            }
            assert!(logged("asked TCP to printer.local:9, refused: a local name"));
            // A lookup for the gateway's own judging: the name judged first,
            // the answer the system resolver's, connecting nothing.
            let addresses = connector.lookup("localhost", 9, until()).unwrap();
            assert!(!addresses.is_empty() && addresses.iter().all(|address| address.ip().is_loopback() && address.port() == 9), "{addresses:?}");
            match connector.lookup("printer.local", 9, until()) {
                Err(crate::broker::connect::Failed::Refused(Refusal::LocalName)) => {}
                other => panic!("{other:?}"),
            }
        }

        /// REQ-7491: the broker hands over a UDP socket connected to the one
        /// port the helper was given, which exchanges datagrams with its peer;
        /// another port is refused.
        #[test]
        fn the_broker_hands_over_a_connected_udp_socket_for_the_one_port() {
            let server = UdpSocket::bind("127.0.0.1:0").unwrap();
            let port = server.local_addr().unwrap().port();
            let connector = served(listed(&["127.0.0.1"], Some(port)));
            let (socket, peer) = connector.udp("127.0.0.1", port, until()).unwrap();
            assert_eq!(peer, server.local_addr().unwrap());
            socket.send(b"quic").unwrap();
            let mut got = [0_u8; 8];
            let (count, from) = server.recv_from(&mut got).unwrap();
            assert_eq!(&got[..count], b"quic");
            server.send_to(b"back", from).unwrap();
            let count = socket.recv(&mut got).unwrap();
            assert_eq!(&got[..count], b"back");
            match connector.udp("127.0.0.1", port.wrapping_add(1).max(1), until()) {
                Err(crate::broker::connect::Failed::Refused(Refusal::NotThisHelpers)) => {}
                other => panic!("{other:?}"),
            }
        }

        /// REQ-7493's instrument: the time from asking for a TCP connection to
        /// holding it, for `COST_SAMPLES` new connections to a listener on
        /// this computer, made directly as the fetcher made them before
        /// DEC-7502, and through the broker's channel, rule and hand-over,
        /// with the median and the 99th percentile of each. Run by hand in
        /// a release build (`cargo test --release -p confine --features
        /// test-support --lib -- --ignored --nocapture cost_per_connection`).
        #[test]
        #[ignore = "a measurement, run by hand in a release build on a quiet machine (REQ-7493)"]
        fn cost_per_connection() {
            /// REQ-7493's least number of new connections measured.
            const COST_SAMPLES: usize = 1_000;
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let accepting = std::thread::spawn(move || {
                for _ in 0..2 * COST_SAMPLES {
                    drop(listener.accept().unwrap());
                }
            });
            let summary = |mut times: Vec<Duration>| {
                times.sort();
                (times[times.len() / 2], times[times.len() * 99 / 100])
            };
            let direct: Vec<Duration> = (0..COST_SAMPLES)
                .map(|_| {
                    let started = Instant::now();
                    drop(TcpStream::connect(address).unwrap());
                    started.elapsed()
                })
                .collect();
            let connector = served(listed(&["127.0.0.1"], None));
            let brokered: Vec<Duration> = (0..COST_SAMPLES)
                .map(|_| {
                    let started = Instant::now();
                    drop(connector.tcp("127.0.0.1", address.port(), until()).unwrap());
                    started.elapsed()
                })
                .collect();
            accepting.join().unwrap();
            let ((direct_median, direct_99), (brokered_median, brokered_99)) = (summary(direct), summary(brokered));
            println!(
                "COST {COST_SAMPLES} connections: direct median {direct_median:?} p99 {direct_99:?}; through the broker median {brokered_median:?} p99 {brokered_99:?}"
            );
        }

        /// DEC-7502 item 2: a helper that breaks the connector's protocol loses
        /// its channel, and with it the network.
        #[test]
        fn a_broken_request_closes_the_channel() {
            let (broker, mut helper) = std::os::unix::net::UnixStream::pair().unwrap();
            serve(ConnectorEnd::new(broker), "test fetcher", listed(&[], None));
            helper.write_all(&[77, 0, 0, 0, 0]).unwrap();
            let mut rest = Vec::new();
            assert_eq!(helper.read_to_end(&mut rest).unwrap(), 0, "the broker closed it");
        }
    }

    struct Refusing;
    impl Judge for Refusing {
        fn name(&self, _: &str) -> Option<Refusal> {
            None
        }
        fn address(&self, _: IpAddr) -> Verdict {
            Verdict { refusal: Some(Refusal::LocalRefused), local: true }
        }
    }

    fn grant(proxy: Option<(&str, u16)>, udp_port: Option<u16>, only: Option<(&str, u16)>) -> Grant {
        Grant { judge: Arc::new(Refusing), proxy: proxy.map(|(h, p)| (h.to_owned(), p)), udp_port, only: only.map(|(h, p)| (h.to_owned(), p)) }
    }

    fn request(transport: Transport, purpose: Purpose, host: &str, port: u16) -> Request {
        Request { id: 1, transport, purpose, host: host.to_owned(), port }
    }

    /// DEC-7502 items 3 and 5: UDP only to the one port given and never
    /// with a proxy, nothing direct with a proxy, through a proxy only when
    /// one was given, and the updater to its own host alone.
    #[test]
    fn a_helper_asks_only_for_what_it_was_given() {
        use Purpose::{Direct, Proxy};
        use Transport::{Tcp, Udp};
        let plain = grant(None, None, None);
        assert!(permitted(&plain, &request(Tcp, Direct, "a.example", 443)));
        assert!(!permitted(&plain, &request(Udp, Direct, "a.example", 443)), "no UDP port given");
        assert!(!permitted(&plain, &request(Tcp, Proxy, "a.example", 443)), "no proxy given");
        let sharing = grant(None, Some(443), None);
        // DEC-8321: on Windows no UDP socket is handed at all.
        assert_eq!(permitted(&sharing, &request(Udp, Direct, "a.example", 443)), HANDS_UDP, "the given port, where UDP is handed");
        assert!(!permitted(&sharing, &request(Udp, Direct, "a.example", 444)), "another port");
        let proxied = grant(Some(("proxy.example", 3128)), Some(443), None);
        assert!(!permitted(&proxied, &request(Tcp, Direct, "a.example", 443)), "nothing direct with a proxy");
        assert!(!permitted(&proxied, &request(Udp, Direct, "a.example", 443)), "no UDP with a proxy");
        assert!(permitted(&proxied, &request(Tcp, Proxy, "a.example", 443)));
        let updater = grant(None, None, Some(("update.example", 443)));
        assert!(permitted(&updater, &request(Tcp, Direct, "UPDATE.example", 443)));
        assert!(!permitted(&updater, &request(Tcp, Direct, "other.example", 443)));
        assert!(!permitted(&updater, &request(Tcp, Direct, "update.example", 80)));
    }

    /// An address written out is the proxy's own answer, with no lookup,
    /// for the core as for the broker's proxy connections (DEC-637
    /// version 4 item 3).
    #[test]
    fn a_proxy_written_out_is_its_own_address() {
        assert_eq!(proxy_address("127.0.0.1", 8080), Ok("127.0.0.1:8080".parse().unwrap()));
        assert_eq!(proxy_address("2001:db8::1", 1080), Ok("[2001:db8::1]:1080".parse().unwrap()));
    }

    /// REQ-7482: at most the bound of new names in a window; a name looked
    /// up already is not counted again; after the window, new ones again.
    #[test]
    fn new_names_are_bounded_by_the_window() {
        let mut names = Names::default();
        let now = Instant::now();
        for index in 0..MAX_NEW_NAMES_PER_WINDOW {
            assert!(names.admit(&format!("n{index}.example"), now));
        }
        assert!(!names.admit("one-more.example", now));
        assert!(names.admit("N0.example", now), "looked up already");
        assert!(names.admit("one-more.example", now + LOOKUP_WINDOW));
    }

    /// Each place is given back, and neither bound is passed.
    #[test]
    fn the_requests_under_way_are_bounded() {
        let own = Arc::new(AtomicUsize::new(0));
        let slots: Vec<Slot> = std::iter::from_fn(|| Slot::take(&own)).take(MAX_CONNECTS_UNDER_WAY + 1).collect();
        assert_eq!(slots.len(), MAX_CONNECTS_UNDER_WAY);
        drop(slots);
        assert_eq!(own.load(Ordering::SeqCst), 0);
    }
}
