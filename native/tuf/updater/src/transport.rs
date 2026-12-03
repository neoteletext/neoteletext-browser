//! The updater's transport for The Update Framework's client: HTTPS to the
//! update host alone (requirement 13.11), over `rustls`, with the engine's
//! HTTP reader (requirement 2.1) and, when the settings name one, through
//! the user's proxy, with no fallback (requirement 19.10's rule).
//!
//! The host is pinned twice over: the transport fetches no address but
//! the update host's, and TLS accepts only that host's certificate. Every
//! body is bounded: no release file is larger than the manifest's bound,
//! compressed or not.

use std::io::{Read, Write};
#[cfg(test)]
use std::net::ToSocketAddrs;
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bytes::Bytes;
use neoteletext_local_access::{AllowList, HostCheck, decide, judge_answer, judge_host};
use neoteletext_web::bytes::Writer;
use neoteletext_web::consts::{CONNECTION_CLOSE, DEFAULT_CONNECT_TIMEOUT_US, DEFAULT_HEADER_LIMIT, IDENTITY, STATUS_NOT_FOUND, STATUS_OK, header};
use neoteletext_web::http::{BodyDecoder, HeadCollector, Method, parse_head, write_header, write_request_line};
use neoteletext_web::proxy::Proxy;
use tough::{Transport, TransportError, TransportErrorKind, TransportStream};
use url::Url;

/// The longest metadata body read: `tough`'s largest limit, 10 MiB for
/// the targets metadata (its `Limits::default`, which the client's test
/// asserts equal), far below a release file's (finding F-81).
pub const MAX_METADATA: usize = 10 * 1024 * 1024;
/// The longest body read: a release file at the manifest's bound, which
/// its compressed form can only exceed by gzip's few bytes of framing.
pub const MAX_BODY: usize = 64 * 1024 * 1024 + 64 * 1024;
const _: () = assert!(update::manifest::MAX_FILE_BYTES < MAX_BODY as u64, "a release file always fits");
/// The longest request written.
const MAX_REQUEST: usize = 4096;
/// Bytes read from the connection at a time.
const READ_SIZE: usize = 16 * 1024;
/// How long a connection, its handshake and each read may take: the
/// engine's connect limit.
const TIMEOUT: Duration = Duration::from_micros(DEFAULT_CONNECT_TIMEOUT_US);
/// How long one request may take in all: its connection, handshake and
/// every read (finding F-81). A release file at the manifest's bound,
/// 64 MiB, at 1 Mbit/s takes about 9 minutes.
pub const REQUEST_DEADLINE: Duration = Duration::from_mins(10);
/// The port of TLS, which the `Host` header leaves unsaid (RFC 9110
/// section 4.2.2).
const HTTPS_PORT: u16 = 443;

/// The addresses `host` and `port` resolve to: the updater has no
/// resolver of its own, so the broker asks the system's for it, judging the
/// name first (DEC-7502).
#[cfg(not(test))]
fn lookup(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    let connector = confine::broker::connect::connector().map_err(|error| error.to_string())?;
    connector.lookup(host, port, deadline()).map_err(|error| format!("cannot resolve {host}: {error}"))
}

/// As above, in this crate's unit tests, which have no broker: the system
/// resolver, for a judged name.
#[cfg(test)]
fn lookup(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    #[expect(clippy::disallowed_methods, reason = "network: the updater's lookup in its unit tests, which have no broker")]
    let answer = (host, port).to_socket_addrs();
    answer.map(Iterator::collect).map_err(|error| format!("cannot resolve {host}: {error}"))
}

/// When an answer from the broker is given up on.
#[cfg(not(test))]
fn deadline() -> Instant {
    let now = Instant::now();
    now.checked_add(TIMEOUT).unwrap_or(now)
}

/// A socket to `address`, or through the proxy for the checked
/// destination `address`: from the broker, which judges it again and
/// connects (DEC-7502); the updater has no network of its own.
#[cfg(not(test))]
fn reach(address: SocketAddr, through_proxy: bool) -> std::io::Result<TcpStream> {
    let connector = confine::broker::connect::connector().map_err(|error| std::io::Error::other(error.to_string()))?;
    let host = address.ip().to_string();
    let reached = if through_proxy { connector.through_proxy(&host, address.port(), deadline()) } else { connector.tcp(&host, address.port(), deadline()) };
    reached.map(|(stream, _)| stream).map_err(|error| std::io::Error::other(error.to_string()))
}

/// As above, in this crate's unit tests: directly, to `address`, which is
/// the proxy's own when one is set.
#[cfg(test)]
fn reach(address: SocketAddr, _through_proxy: bool) -> std::io::Result<TcpStream> {
    #[expect(clippy::disallowed_methods, reason = "network: the updater's connection in its unit tests, which have no broker")]
    let connected = TcpStream::connect_timeout(&address, TIMEOUT);
    connected
}

/// HTTPS to one host.
#[derive(Clone)]
pub struct Https {
    host: String,
    port: u16,
    tls: Arc<rustls::ClientConfig>,
    proxy: Option<Proxy>,
    /// The local access, none but in a test of the release tool, whose
    /// test host is on this computer ([`Https::allowing_this_computer`]).
    local: Option<AllowList>,
    /// The bound on the next release file's body ([`Https::expect_target`]).
    target_limit: Arc<AtomicUsize>,
}

impl std::fmt::Debug for Https {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Https").field("host", &self.host).field("port", &self.port).field("proxy", &self.proxy).finish_non_exhaustive()
    }
}

impl Https {
    /// The transport to `host` on `port`, trusting the certificate `root`
    /// (DER) if given, else Mozilla's roots, through `proxy` if given.
    ///
    /// # Errors
    /// When the root is not a certificate.
    pub fn new(host: &str, port: u16, root: Option<&[u8]>, proxy: Option<Proxy>) -> Result<Self, String> {
        let mut roots = rustls::RootCertStore::empty();
        match root {
            Some(der) => roots.add(rustls::pki_types::CertificateDer::from(der.to_vec())).map_err(|error| format!("the test root: {error}"))?,
            None => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
        }
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|error| error.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Self { host: host.to_owned(), port, tls: Arc::new(tls), proxy, local: None, target_limit: Arc::new(AtomicUsize::new(MAX_BODY)) })
    }

    /// The same transport, allowed to reach this computer, as
    /// `--allow-local-ips=localhost` allows it: for the release tool's
    /// tests alone, whose test host listens on `localhost`. No setting and
    /// no environment variable reaches it (DEC-7466 item 1).
    #[must_use]
    pub fn allowing_this_computer(mut self) -> Self {
        self.local = AllowList::parse([neoteletext_local_access::list::LOCALHOST]).ok();
        self
    }

    /// Whether `address` may be reached, by the one rule: with no local
    /// access, only a public address (DEC-7466).
    fn reachable(&self, address: IpAddr) -> bool {
        decide(self.local.as_ref(), None, address).is_reached()
    }

    /// The `Host` header's value.
    fn authority(&self) -> String {
        if self.port == HTTPS_PORT { self.host.clone() } else { format!("{}:{}", self.host, self.port) }
    }

    /// The update host's addresses, by the one local access rule with no
    /// local access but a test's (DEC-7466, DEC-7470): the host judged before any
    /// lookup (DEC-7467 item 3), and an answer holding any address on this
    /// computer or the local network refused whole (REQ-7480). A test's
    /// host is an address written out, never resolved.
    fn destinations(&self) -> Result<Vec<SocketAddr>, String> {
        let addresses: Vec<SocketAddr> = match judge_host(&self.host, self.local.as_ref()) {
            HostCheck::Refused(why) => return Err(format!("{}: refused before any lookup ({why:?})", self.host)),
            HostCheck::Address(address) => vec![SocketAddr::new(address, self.port)],
            HostCheck::Resolve => {
                let answer = lookup(&self.host, self.port)?;
                // `localhost` and the names under it lead nowhere but this
                // computer, or their answer is refused whole (finding
                // P09-2 of the security review of 3 December 2026).
                judge_answer(&self.host, answer.iter().map(SocketAddr::ip))
                    .map_err(|why| format!("{}: a name of this computer that resolved to an address elsewhere ({why:?})", self.host))?;
                answer
            }
        };
        if let Some(local) = addresses.iter().find(|address| !self.reachable(address.ip())) {
            return Err(format!("{} resolves to {}, on this computer or the local network", self.host, local.ip()));
        }
        if addresses.is_empty() { Err(format!("{} has no address", self.host)) } else { Ok(addresses) }
    }

    /// A TCP connection to the host, or to the proxy and through it, asked
    /// for the host's first checked address, never its name (DEC-637
    /// version 4); the proxy's own address is reached as the proxy alone.
    fn connect(&self) -> Result<Tunnel, String> {
        let destinations = self.destinations()?;
        // Through a proxy the broker is given the checked destination and
        // connects the proxy's own address itself; in a unit test, with no
        // broker, the proxy's address is connected here.
        let targets = match &self.proxy {
            Some(_) if !cfg!(test) => destinations.iter().copied().take(1).collect(),
            Some(proxy) => lookup(&proxy.host, proxy.port)?,
            None => destinations.clone(),
        };
        let mut last = String::from("no address to connect to");
        for address in targets {
            let connected = reach(address, self.proxy.is_some());
            match connected {
                Ok(mut stream) => {
                    stream.set_read_timeout(Some(TIMEOUT)).map_err(|error| error.to_string())?;
                    stream.set_write_timeout(Some(TIMEOUT)).map_err(|error| error.to_string())?;
                    // The host's first bytes may come in the same reads as
                    // the proxy's answer; the engine returns them, and they
                    // are read first (finding F-87).
                    let early = if let (Some(proxy), Some(&destination)) = (&self.proxy, destinations.first()) {
                        proxy.open_tunnel(&mut stream, destination).map_err(|error| error.to_string())?
                    } else {
                        // The address reached is judged as the one asked.
                        let peer = stream.peer_addr().map_err(|error| error.to_string())?;
                        if peer != address || !self.reachable(peer.ip()) {
                            return Err(format!("the connection reached {peer}, which is refused"));
                        }
                        Vec::new()
                    };
                    return Ok(Tunnel { early, at: 0, stream });
                }
                Err(error) => last = format!("cannot connect to {address}: {error}"),
            }
        }
        Err(last)
    }

    /// Bounds the body of the next release file fetched to `bound` bytes:
    /// the updater asks for one at a time, knowing its length from the
    /// manifest (finding F-81).
    pub fn expect_target(&self, bound: usize) {
        self.target_limit.store(bound.min(MAX_BODY), Ordering::Relaxed);
    }

    /// Fetches `path` from the host: its body, at most `limit` bytes, or
    /// `None` when the host has no such file; the whole within
    /// [`REQUEST_DEADLINE`].
    ///
    /// # Errors
    /// On any failure of the connection, TLS or HTTP, or the deadline.
    pub fn get(&self, path: &str, limit: usize) -> Result<Option<Vec<u8>>, String> {
        let deadline = Instant::now().checked_add(REQUEST_DEADLINE).ok_or("the clock cannot count the deadline")?;
        let name = rustls::pki_types::ServerName::try_from(self.host.clone()).map_err(|error| error.to_string())?;
        let connection = rustls::ClientConnection::new(Arc::clone(&self.tls), name).map_err(|error| error.to_string())?;
        let mut stream = rustls::StreamOwned::new(connection, self.connect()?);
        let mut request = [0_u8; MAX_REQUEST];
        let mut writer = Writer::new(&mut request);
        let overflow = |_| String::from("the request is too long");
        write_request_line(&mut writer, Method::Get, path).map_err(overflow)?;
        write_header(&mut writer, header::HOST, self.authority().as_bytes()).map_err(overflow)?;
        write_header(&mut writer, header::ACCEPT_ENCODING, IDENTITY).map_err(overflow)?;
        write_header(&mut writer, header::CONNECTION, CONNECTION_CLOSE).map_err(overflow)?;
        writer.put(b"\r\n").map_err(overflow)?;
        stream.write_all(writer.written()).map_err(|error| format!("cannot send the request: {error}"))?;
        stream.flush().map_err(|error| format!("cannot send the request: {error}"))?;
        read_response(&mut Timed { stream: &mut stream, deadline }, limit, deadline)
    }
}

/// Reads one response, by the engine's rules, its body at most `limit`
/// bytes, and the whole by `deadline` (finding F-81): its body on success,
/// `None` on "not found".
///
/// # Errors
/// On a response the update host may not send, or a connection that fails.
pub fn read_response(stream: &mut impl Read, limit: usize, deadline: Instant) -> Result<Option<Vec<u8>>, String> {
    let late = || String::from("the update host did not answer within the request's deadline");
    let mut head = vec![0_u8; DEFAULT_HEADER_LIMIT];
    let mut collector = HeadCollector::default();
    let mut chunk = vec![0_u8; READ_SIZE];
    let mut rest: Vec<u8> = Vec::new();
    loop {
        if Instant::now() >= deadline {
            return Err(late());
        }
        let read = stream.read(&mut chunk).map_err(|error| format!("the connection failed: {error}"))?;
        if read == 0 {
            return Err(String::from("the connection closed before the response's head ended"));
        }
        let piece = chunk.get(..read).unwrap_or_default();
        let (used, complete) = collector.feed(&mut head, piece).map_err(|error| format!("{error:?}"))?;
        if complete {
            rest.extend_from_slice(piece.get(used..).unwrap_or_default());
            break;
        }
    }
    let parsed = parse_head(head.get(..collector.len()).unwrap_or_default()).map_err(|error| format!("a response the update host may not send: {error:?}"))?;
    if parsed.status == STATUS_NOT_FOUND {
        return Ok(None);
    }
    if parsed.status != STATUS_OK {
        return Err(format!("the update host answered {}", parsed.status));
    }
    let mut decoder = BodyDecoder::new(parsed.framing, limit.min(MAX_BODY)).map_err(|error| format!("{error:?}"))?;
    let mut body = Vec::new();
    let mut pending = rest;
    loop {
        let mut input = pending.as_slice();
        while !input.is_empty() && !decoder.is_done() {
            let step = decoder.feed(input).map_err(|error| format!("{error:?}"))?;
            body.extend_from_slice(step.data);
            input = input.get(step.consumed..).unwrap_or_default();
            if step.consumed == 0 && step.data.is_empty() {
                break;
            }
        }
        if decoder.is_done() {
            return Ok(Some(body));
        }
        if Instant::now() >= deadline {
            return Err(late());
        }
        let read = match stream.read(&mut chunk) {
            Ok(read) => read,
            // A server that ends without TLS's close_notify ends a body
            // framed by the connection's end the same way.
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => 0,
            Err(error) => return Err(format!("the connection failed: {error}")),
        };
        if read == 0 {
            decoder.finish_at_close().map_err(|error| format!("{error:?}"))?;
            return Ok(Some(body));
        }
        pending = chunk.get(..read).unwrap_or_default().to_vec();
    }
}

/// The connection to the update host, directly or through the proxy, with
/// the host's bytes that came with the proxy's answer, read first.
struct Tunnel {
    early: Vec<u8>,
    at: usize,
    stream: TcpStream,
}

impl Read for Tunnel {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let early = self.early.get(self.at..).unwrap_or_default();
        if early.is_empty() {
            return self.stream.read(buffer);
        }
        let n = early.len().min(buffer.len());
        let (to, _) = buffer.split_at_mut(n);
        to.copy_from_slice(early.get(..n).unwrap_or_default());
        self.at = self.at.saturating_add(n);
        Ok(n)
    }
}

impl Write for Tunnel {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.stream.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

/// A connection read no later than its deadline: each read waits at most
/// what is left of it.
struct Timed<'a> {
    stream: &'a mut rustls::StreamOwned<rustls::ClientConnection, Tunnel>,
    deadline: Instant,
}

impl Read for Timed<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "the request's deadline passed"));
        }
        self.stream.sock.stream.set_read_timeout(Some(left.min(TIMEOUT)))?;
        self.stream.read(buffer)
    }
}

fn transport_error(kind: TransportErrorKind, url: &Url, why: String) -> TransportError {
    TransportError::new_with_cause(kind, url, why)
}

/// The repository's folder an address is in, which says the bound its
/// file is read to: metadata to `tough`'s own bound, a release file to
/// the bound the updater gave for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Folder {
    /// `/metadata/`.
    Metadata,
    /// `/targets/`.
    Targets,
}

impl Folder {
    /// The folder's name on the update host.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Metadata => "metadata",
            Self::Targets => "targets",
        }
    }
}

/// What the update host `host`, at `port`, is asked for `url`: the
/// request's path with its query, and the repository's folder it is in.
/// The transport asks nothing else, of no other host: whatever address
/// the update library makes of a file's name, this is all that leaves.
///
/// # Errors
/// Why the address is refused: it is not the update host's over HTTPS,
/// or it is in neither of the repository's two folders.
pub fn asked_of(host: &str, port: u16, url: &Url) -> Result<(String, Folder), &'static str> {
    if url.scheme() != "https" || url.host_str() != Some(host) || url.port_or_known_default() != Some(port) {
        return Err("not the update host");
    }
    let mut path = url.path().to_owned();
    if let Some(query) = url.query() {
        path.push('?');
        path.push_str(query);
    }
    let folder = if url.path().starts_with(METADATA_FOLDER) {
        Folder::Metadata
    } else if url.path().starts_with(TARGETS_FOLDER) {
        Folder::Targets
    } else {
        return Err("not the update repository's layout");
    };
    Ok((path, folder))
}

/// The repository's folder of metadata on the update host, as a path.
const METADATA_FOLDER: &str = "/metadata/";
/// Its folder of release files.
const TARGETS_FOLDER: &str = "/targets/";

#[async_trait]
impl Transport for Https {
    async fn fetch(&self, url: Url) -> Result<TransportStream, TransportError> {
        let (path, limit) = match asked_of(&self.host, self.port, &url) {
            Ok((path, Folder::Metadata)) => (path, MAX_METADATA),
            Ok((path, Folder::Targets)) => (path, self.target_limit.load(Ordering::Relaxed)),
            Err(why) => return Err(transport_error(TransportErrorKind::UnsupportedUrlScheme, &url, String::from(why))),
        };
        // Blocking: the updater runs one request at a time, on the one
        // thread its runtime has.
        match self.get(&path, limit) {
            Ok(Some(body)) => Ok(Box::pin(futures::stream::iter([Ok(Bytes::from(body))]))),
            Ok(None) => Err(transport_error(TransportErrorKind::FileNotFound, &url, String::from("not on the update host"))),
            Err(why) => Err(transport_error(TransportErrorKind::Other, &url, why)),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::arithmetic_side_effects, reason = "a test")]
mod tests {
    use super::*;

    /// rdm TODO-7439: whatever address is made of a file's name, the
    /// transport asks only the update host, over HTTPS, in one of the
    /// repository's two folders; the folders' names and their paths agree.
    #[test]
    fn only_the_update_host_is_asked_and_only_in_the_repositorys_folders() {
        let asked = |url: &str| asked_of("updates.example", 443, &Url::parse(url).unwrap());
        assert_eq!(asked("https://updates.example/targets/1.2.3/linux/a.gz?x=1"), Ok((String::from("/targets/1.2.3/linux/a.gz?x=1"), Folder::Targets)));
        assert_eq!(asked("https://updates.example/metadata/2.root.json"), Ok((String::from("/metadata/2.root.json"), Folder::Metadata)));
        assert_eq!(asked("https://updates.example/targets/../elsewhere"), Err("not the update repository's layout"));
        for other in ["http://updates.example/targets/a", "https://elsewhere.example/targets/a", "https://updates.example:8443/targets/a", "file:///targets/a"]
        {
            assert_eq!(asked(other), Err("not the update host"), "{other}");
        }
        assert_eq!(
            (format!("/{}/", Folder::Metadata.name()), format!("/{}/", Folder::Targets.name())),
            (METADATA_FOLDER.to_owned(), TARGETS_FOLDER.to_owned())
        );
    }

    /// A deadline no test reaches.
    fn far() -> Instant {
        Instant::now() + Duration::from_secs(3600)
    }

    /// A response's head, then a body of zeros that never ends.
    struct Endless {
        head: Vec<u8>,
        at: usize,
    }

    impl Read for Endless {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            let rest = self.head.get(self.at..).unwrap_or_default();
            let n = rest.len().min(buffer.len());
            if n > 0 {
                buffer[..n].copy_from_slice(&rest[..n]);
                self.at += n;
                return Ok(n);
            }
            buffer.fill(0);
            Ok(buffer.len())
        }
    }

    /// A response's head, then its body a byte at a time, slowly.
    struct Trickle {
        head: Vec<u8>,
        at: usize,
    }

    impl Read for Trickle {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            if let Some(&byte) = self.head.get(self.at) {
                self.at += 1;
                buffer[0] = byte;
                return Ok(1);
            }
            std::thread::sleep(Duration::from_millis(10));
            buffer[0] = b'x';
            Ok(1)
        }
    }

    /// rdm TODO-7390: the addresses that break the `url` crate's slicing
    /// by position (one that ends at an empty authority, a user name with
    /// no password, and their neighbours), alone and joined to the
    /// repository's folders as the update library joins a file's name,
    /// are each refused by what they name, with no request made and no
    /// panic. The transport reads an address by the crate's accessors
    /// only; this is run in a debug build, where the crate's assertions
    /// are on.
    #[test]
    fn an_address_that_breaks_position_slicing_is_refused_by_what_it_names() {
        const HARD: [&str; 14] = [
            "foo://",
            "web://",
            "foo://x",
            "foo://?q",
            "foo:",
            "x://@",
            "x://:@",
            "x://u@",
            "ssh://me@example.net",
            "https://me@other.example/metadata/a",
            "https://me@update.example/elsewhere",
            "https://:pw@update.example/elsewhere?q",
            "//me@update.example/elsewhere",
            "http://me@update.example/metadata/a",
        ];
        let https = Https::new("update.example", HTTPS_PORT, None, None).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let bases = [Url::parse("https://update.example/metadata/").unwrap(), Url::parse("https://update.example/targets/").unwrap()];
        let mut refused = 0;
        for hard in HARD {
            let urls = Url::parse(hard).into_iter().chain(bases.iter().filter_map(|base| base.join(hard).ok()));
            for url in urls {
                let Err(error) = runtime.block_on(https.fetch(url.clone())) else { panic!("{url} was fetched") };
                assert!(matches!(error.kind(), TransportErrorKind::UnsupportedUrlScheme), "{url}: {error}");
                refused += 1;
            }
        }
        assert!(refused >= HARD.len(), "{refused} addresses were refused");
    }

    /// Finding F-81: metadata is read to its own bound, far below a
    /// release file's, however long the body the host sends.
    #[test]
    fn metadata_is_read_to_its_own_bound() {
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", MAX_METADATA + 1).into_bytes();
        assert!(read_response(&mut Endless { head, at: 0 }, MAX_METADATA, far()).is_err());
    }

    /// Finding F-81: a host that sends its body a byte at a time is cut at
    /// the request's deadline, however short each wait.
    #[test]
    fn a_trickling_host_is_cut_at_the_deadline() {
        let head = b"HTTP/1.1 200 OK\r\nContent-Length: 200\r\n\r\n".to_vec();
        let started = Instant::now();
        let deadline = started + Duration::from_millis(300);
        assert!(read_response(&mut Trickle { head, at: 0 }, MAX_BODY, deadline).is_err(), "cut");
        assert!(started.elapsed() < Duration::from_secs(1), "at the deadline: {:?}", started.elapsed());
    }

    #[test]
    fn a_response_is_read_by_the_engines_rules() {
        let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec();
        assert_eq!(read_response(&mut ok.as_slice(), MAX_BODY, far()).unwrap(), Some(b"hello".to_vec()));
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\n\r\n".to_vec();
        assert_eq!(read_response(&mut chunked.as_slice(), MAX_BODY, far()).unwrap(), Some(b"hello".to_vec()));
        let missing = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec();
        assert_eq!(read_response(&mut missing.as_slice(), MAX_BODY, far()).unwrap(), None);
        let short = b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nhello".to_vec();
        assert!(read_response(&mut short.as_slice(), MAX_BODY, far()).is_err(), "truncated");
        let compressed = b"HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\nContent-Length: 1\r\n\r\nx".to_vec();
        assert!(read_response(&mut compressed.as_slice(), MAX_BODY, far()).is_err(), "the profile refuses encodings");
        let error = b"HTTP/1.1 500 Oops\r\nContent-Length: 0\r\n\r\n".to_vec();
        assert!(read_response(&mut error.as_slice(), MAX_BODY, far()).is_err());
        let huge = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", MAX_BODY + 1).into_bytes();
        assert!(read_response(&mut huge.as_slice(), MAX_BODY, far()).is_err(), "beyond the bound");
    }

    /// Finding F-87: the host's first bytes, arriving with the proxy's
    /// answer to `CONNECT`, are read first through the tunnel, not lost.
    #[test]
    fn the_bytes_after_a_proxys_answer_are_kept() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let proxy = std::thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                client.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\nEARLY").unwrap();
        });
        // A public address written out, which the proxy is asked for: the
        // tunnel takes an address, and a test resolves no name.
        let https = Https::new("93.184.216.34", HTTPS_PORT, None, Some(Proxy::parse(&format!("http://127.0.0.1:{port}")).unwrap())).unwrap();
        let mut tunnel = https.connect().unwrap();
        proxy.join().unwrap();
        let mut first = Vec::new();
        tunnel.read_to_end(&mut first).unwrap();
        assert_eq!(first, b"EARLY");
    }

    /// DEC-7466 and DEC-7470: the updater reaches nothing on this computer
    /// or the local network: an address written out, a local name and a
    /// proxy asked for a local destination are refused before any
    /// connection; only a test of the release tool, allowed this computer,
    /// reaches it. On the code before, each was connected to.
    #[test]
    fn the_update_host_is_judged_by_the_one_rule() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let proxy = Proxy::parse(&format!("http://127.0.0.1:{port}")).unwrap();
        for https in [
            Https::new("127.0.0.1", port, None, None).unwrap(),
            Https::new("localhost", port, None, None).unwrap(),
            Https::new("10.0.0.1", HTTPS_PORT, None, Some(proxy)).unwrap(),
        ] {
            assert!(https.connect().is_err(), "{https:?}");
            assert!(listener.accept().is_err(), "nothing reached the server or the proxy: {https:?}");
        }
        assert!(Https::new("127.0.0.1", port, None, None).unwrap().allowing_this_computer().connect().is_ok());
    }
}
