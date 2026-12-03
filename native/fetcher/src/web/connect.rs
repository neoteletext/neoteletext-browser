//! A connection's opening through the gateway (`crate::gateway`,
//! DEC-7470): the host judged before any lookup, the name resolved, each
//! address it resolves to checked against the local-network rule before
//! it is connected to and the peer checked after (neoteletext-common's
//! DEC-7315, finding F-62), the gateway's connect step, which asks a
//! proxy for the checked address, and TLS with HTTP/2 offered, all under
//! one deadline (finding F-63). The same protections as the channel
//! fetcher's `transport::opening`, on tokio's sockets.

use std::cell::{Cell, RefCell};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use neoteletext_transport::{MAX_ATTEMPTS, Purpose, ReachError};
use neoteletext_web::http::HeadCollector;
use neoteletext_web::proxy::{
    Proxy, ProxyKind, SOCKS_GREETING, SOCKS_MAX_REPLY, read_connect_reply, read_socks_choice, read_socks_reply, socks_reply_length, write_connect,
    write_socks_connect,
};
use protocol::local_access::{LocalAccess, LocalAccessRecord, LocalKind, LocalOutcome, MAX_TARGET_BYTES};
use protocol::web::{AddressSpace, FromWebClient, Reason};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::{Semaphore, mpsc};
use tokio_rustls::client::TlsStream;

use super::limits::{HEAD_TIMEOUT, OPEN_DEADLINE};
use super::local::{Access, Asker, failure, local_access, space_of};
use crate::gateway::{Gateway, Judged};
use crate::transport::MAX_RESOLVING;

/// The protocols offered in the TLS handshake (RFC 7301), HTTP/2 first.
const ALPN_HTTP2: &[u8] = b"h2";
const ALPN_HTTP1: &[u8] = b"http/1.1";

/// The longest answer to `CONNECT` read: the engine's default head limit.
const MAX_CONNECT_REPLY: usize = neoteletext_web::consts::DEFAULT_HEADER_LIMIT;
/// Bytes read from the proxy at a time while its answer is awaited.
const CONNECT_READ: usize = 1024;
/// The longest proxy request: a SOCKS5 request with the longest name, or
/// `CONNECT` with it twice and its fixed words (as the engine's tunnel).
const MAX_PROXY_REQUEST: usize = 4 + 1 + 255 + 2 + 32 + 255 + 64;

tokio::task_local! {
    /// The tab and the kind of the request a task serves, for the log of
    /// local access (DEC-7466 item 4): set by the client when it starts
    /// the request's task, never from what a script host sent but its
    /// kind.
    pub(crate) static ASKING: (u32, LocalKind);
}

/// Where the record of each local access request goes: the trusted core,
/// by the process's queue of events. A full queue holds no record: it is
/// counted, and the count goes with the next one sent, so that a page
/// cannot hold the process back or grow it with requests that fail.
#[derive(Default)]
pub(crate) struct LocalLog {
    to_core: RefCell<Option<mpsc::Sender<(u32, FromWebClient)>>>,
    unwritten: Cell<u32>,
}

impl LocalLog {
    /// Sends the records to `to_core` from now on.
    pub(crate) fn send_to(&self, to_core: mpsc::Sender<(u32, FromWebClient)>) {
        *self.to_core.borrow_mut() = Some(to_core);
    }

    /// Records a request of the task's tab and kind for `target` and
    /// `port`, given `outcome`. A request with no task's tab (none of a
    /// script's) is not one to log.
    fn record(&self, target: &str, port: u16, outcome: LocalOutcome) {
        let Ok((tab, kind)) = ASKING.try_with(|asking| *asking) else { return };
        let Some(to_core) = self.to_core.borrow().clone() else { return };
        let target = if target.len() > MAX_TARGET_BYTES { String::from("(a name too long to log)") } else { protocol::clean(target, MAX_TARGET_BYTES) };
        let record = LocalAccessRecord { target, port, kind, outcome, unwritten: self.unwritten.get() };
        match to_core.try_send((tab, FromWebClient::LocalAccess(record))) {
            Ok(()) => self.unwritten.set(0),
            Err(_) => self.unwritten.set(self.unwritten.get().saturating_add(1)),
        }
    }
}

/// The outcome the log says for `access`.
const fn outcome_of(access: Access) -> LocalOutcome {
    match access {
        Access::Public | Access::Allowed => LocalOutcome::Allowed,
        Access::NoFlag => LocalOutcome::NoFlag,
        Access::NotListed => LocalOutcome::NotListed,
        Access::NeedsLocalNetwork | Access::NeedsThisDevice => LocalOutcome::NeedsPermission,
        Access::Refused => LocalOutcome::Refused,
    }
}

/// A resolver a test puts in the operating system's place.
pub(crate) type Names = Rc<dyn Fn(&str, u16) -> Vec<SocketAddr>>;

/// The kind of connection a TLS configuration is for. Each kind has a
/// configuration, and so a store of sessions, of its own (finding P08-2 of
/// the security review of 3 December 2026): rustls keeps resumable
/// sessions in the configuration, keyed by the server's name alone, so a
/// session given to a request with credentials would otherwise resume a
/// connection for a request without, and a server could tell the two are
/// one viewer's. The split follows the pool's own key, which keeps the two
/// kinds of connection apart as the Fetch standard's connection pool key
/// asks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TlsUse {
    /// A request with credentials, offering HTTP/2 and HTTP/1.1.
    Credentialed,
    /// A request without credentials, offering HTTP/2 and HTTP/1.1.
    Uncredentialed,
    /// A WebSocket, offering HTTP/1.1 alone, whose upgrade is HTTP/1.1's;
    /// it always carries credentials (the Fetch standard's credentials
    /// mode `include`).
    Socket,
}

/// The TLS configurations of a web client, one for each [`TlsUse`], each
/// with its own new store of sessions.
struct Tls {
    credentialed: Arc<rustls::ClientConfig>,
    uncredentialed: Arc<rustls::ClientConfig>,
    socket: Arc<rustls::ClientConfig>,
}

impl Tls {
    /// The configurations of a web client that trusts `roots`: the
    /// engine's (resumption, no early data, ring), made anew for each, so
    /// that each has a store of sessions no other shares.
    fn new(roots: &rustls::RootCertStore) -> Self {
        let made = |protocols: &[&[u8]]| {
            let mut config = neoteletext_transport::client_config(roots.clone());
            config.alpn_protocols = protocols.iter().map(|protocol| protocol.to_vec()).collect();
            Arc::new(config)
        };
        Self { credentialed: made(&[ALPN_HTTP2, ALPN_HTTP1]), uncredentialed: made(&[ALPN_HTTP2, ALPN_HTTP1]), socket: made(&[ALPN_HTTP1]) }
    }

    /// The configuration for `tls_use`.
    fn of(&self, tls_use: TlsUse) -> Arc<rustls::ClientConfig> {
        Arc::clone(match tls_use {
            TlsUse::Credentialed => &self.credentialed,
            TlsUse::Uncredentialed => &self.uncredentialed,
            TlsUse::Socket => &self.socket,
        })
    }
}

/// What every connection is opened with.
pub(crate) struct Settings {
    /// The local access the browser was started with
    /// (`--allow-local-ips`, DEC-7466): none, and nothing on this computer
    /// or the local network is reached.
    pub(crate) local: Option<LocalAccess>,
    /// Where each local access request is told.
    pub(crate) log: LocalLog,
    /// The gateway every lookup and connection goes through (DEC-7470),
    /// made from `local` and `proxy` once, when the client starts
    /// ([`Self::gateway`]).
    gateway: std::cell::OnceCell<Arc<Gateway>>,
    /// In a test, the addresses taken as on the internet: every test
    /// server is on this computer, and this is how one stands for a
    /// server out there. No build but a test's has it.
    #[cfg(test)]
    pub(crate) taken_as_public: Vec<IpAddr>,
    /// In a test, a channel on plain `http` whose scripts rule P8 does not
    /// hold to their channel (`ChannelPolicy::unheld`): the tests of the
    /// Fetch standard's other rules stand a channel at `http://site.test`
    /// for the `https` channel those rules serve. A test of rule P8 sets it
    /// false. No build but a test's has it.
    #[cfg(test)]
    pub(crate) plain_channel_unheld: bool,
    /// The proxy every connection goes through, if one.
    pub(crate) proxy: Option<Proxy>,
    /// The roots TLS trusts.
    roots: rustls::RootCertStore,
    /// TLS as connections have it, one configuration for each kind of
    /// connection; made anew when the jar is forgotten.
    tls: RefCell<Tls>,
    /// A test's resolver.
    pub(crate) names: Option<Names>,
    /// The one deadline over a connection's opening: [`OPEN_DEADLINE`],
    /// which a test shortens.
    pub(crate) open_deadline: Duration,
    /// The longest wait for an answer's head: [`HEAD_TIMEOUT`], which a
    /// test shortens.
    pub(crate) head_timeout: Duration,
}

impl Settings {
    /// The settings of a web client that trusts `roots`.
    pub(crate) fn new(local: Option<LocalAccess>, proxy: Option<Proxy>, roots: rustls::RootCertStore) -> Self {
        let tls = RefCell::new(Tls::new(&roots));
        Self {
            local,
            log: LocalLog::default(),
            gateway: std::cell::OnceCell::new(),
            #[cfg(test)]
            taken_as_public: Vec::new(),
            #[cfg(test)]
            plain_channel_unheld: false,
            proxy,
            roots,
            tls,
            names: None,
            open_deadline: OPEN_DEADLINE,
            head_timeout: HEAD_TIMEOUT,
        }
    }

    /// The gateway, made from the local access and the proxy the first
    /// time it is asked for, which the client does as it starts: the
    /// proxy's name is resolved then, once (DEC-637 version 4 item 3).
    pub(crate) fn gateway(&self) -> Arc<Gateway> {
        Arc::clone(self.gateway.get_or_init(|| {
            #[cfg(test)]
            if !self.taken_as_public.is_empty() {
                // A test server on this computer standing for one on the
                // internet: the connect step's own check is given every
                // local address, as the front takes these for public.
                let all = LocalAccess::parse([protocol::local_access::ALL]).ok();
                return Arc::new(Gateway::new(all.as_ref(), self.proxy.as_ref()).judged_as(self.local.as_ref()));
            }
            Arc::new(Gateway::new(self.local.as_ref(), self.proxy.as_ref()))
        }))
    }

    /// Why the page `page` may not ask `ip` at `port`, if it may not, by
    /// the one rule (`local::local_access`, DEC-7466 on DEC-7315); a
    /// request for an address on this computer or the local network is
    /// logged either way.
    pub(crate) fn refusal(&self, ip: IpAddr, port: u16, page: Asker) -> Option<Reason> {
        #[cfg(test)]
        if self.taken_as_public.contains(&ip.to_canonical()) {
            return None;
        }
        let access = self.access(ip, page);
        if space_of(ip) != AddressSpace::Public {
            self.log.record(&ip.to_canonical().to_string(), port, outcome_of(access));
        }
        failure(access)
    }

    /// The TLS configuration for a connection of the kind `tls_use`.
    fn tls(&self, tls_use: TlsUse) -> Arc<rustls::ClientConfig> {
        self.tls.borrow().of(tls_use)
    }

    /// Forgets every TLS session kept to resume a connection: each
    /// configuration is made anew, with a new, empty store (finding P08-2
    /// of the security review of 3 December 2026). A connection already
    /// open keeps the configuration it was made with until it ends.
    pub(crate) fn forget_sessions(&self) {
        *self.tls.borrow_mut() = Tls::new(&self.roots);
    }

    /// What the one rule gives the page `page` asking `ip`, unlogged.
    fn access(&self, ip: IpAddr, page: Asker) -> Access {
        #[cfg(test)]
        if self.taken_as_public.contains(&ip.to_canonical()) {
            return Access::Allowed;
        }
        local_access(self.local.as_ref(), Some(page), ip)
    }
}

/// A stream whose first bytes were already read: what came from the host
/// in the same read as the proxy's answer.
pub(crate) struct Prefixed<S> {
    early: Vec<u8>,
    taken: usize,
    inner: S,
}

impl<S: AsyncRead + Unpin> AsyncRead for Prefixed<S> {
    fn poll_read(mut self: Pin<&mut Self>, context: &mut Context<'_>, buffer: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        let early = this.early.get(this.taken..).unwrap_or_default();
        if early.is_empty() {
            return Pin::new(&mut this.inner).poll_read(context, buffer);
        }
        let count = early.len().min(buffer.remaining());
        buffer.put_slice(early.get(..count).unwrap_or_default());
        this.taken = this.taken.saturating_add(count);
        Poll::Ready(Ok(()))
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Prefixed<S> {
    fn poll_write(mut self: Pin<&mut Self>, context: &mut Context<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(context, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(context)
    }
}

/// An open connection's bytes: plain, or through TLS.
pub(crate) enum Stream {
    /// Plain.
    Plain(Prefixed<TcpStream>),
    /// Through TLS.
    Tls(Box<TlsStream<Prefixed<TcpStream>>>),
}

impl AsyncRead for Stream {
    fn poll_read(mut self: Pin<&mut Self>, context: &mut Context<'_>, buffer: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        match &mut *self {
            Self::Plain(stream) => Pin::new(stream).poll_read(context, buffer),
            Self::Tls(stream) => Pin::new(stream).poll_read(context, buffer),
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(mut self: Pin<&mut Self>, context: &mut Context<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
        match &mut *self {
            Self::Plain(stream) => Pin::new(stream).poll_write(context, bytes),
            Self::Tls(stream) => Pin::new(stream).poll_write(context, bytes),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut *self {
            Self::Plain(stream) => Pin::new(stream).poll_flush(context),
            Self::Tls(stream) => Pin::new(stream).poll_flush(context),
        }
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut *self {
            Self::Plain(stream) => Pin::new(stream).poll_shutdown(context),
            Self::Tls(stream) => Pin::new(stream).poll_shutdown(context),
        }
    }
}

/// A connection opened.
pub(crate) struct Opened {
    /// Its bytes.
    pub(crate) stream: Stream,
    /// Whether the server chose HTTP/2.
    pub(crate) http2: bool,
    /// The address reached; none through a proxy, which reaches it.
    pub(crate) peer: Option<IpAddr>,
}

/// The slots names are resolved in: at most [`MAX_RESOLVING`] at once, as
/// the channel fetcher's.
pub(crate) fn resolving() -> Arc<Semaphore> {
    Arc::new(Semaphore::new(MAX_RESOLVING))
}

/// The addresses `host` resolves to. The operating system's resolver
/// cannot be interrupted, so it runs on a thread of its own that ends when
/// the resolver gives up, holding its slot until then; a name that cannot
/// start resolving fails as one that timed out.
async fn resolve(settings: &Settings, resolving: &Arc<Semaphore>, host: &str, port: u16) -> Result<Vec<SocketAddr>, Reason> {
    // What the host is, before any lookup (REQ-7478): an address written
    // out is never given to the resolver, and a local name, one that is no
    // DNS name and one the resolver would read as a number are refused
    // here, so that a page causes no lookup of them on the local network;
    // and at most so many new names in a window (REQ-7482).
    match settings.gateway().judge(host) {
        Judged::Address(ip) => Ok(vec![SocketAddr::new(ip, port)]),
        Judged::Refused => {
            settings.log.record(host, port, LocalOutcome::LocalName);
            Err(Reason::LocalName)
        }
        Judged::Busy => Err(Reason::Busy),
        Judged::Resolve => lookup(settings, resolving, host, port).await,
    }
}

/// The addresses the gateway's resolver gives `host`, a name already
/// judged; a test's resolver in its place.
async fn lookup(settings: &Settings, resolving: &Arc<Semaphore>, host: &str, port: u16) -> Result<Vec<SocketAddr>, Reason> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let answer = if let Some(names) = &settings.names {
        names(host, port)
    } else {
        let slot = Arc::clone(resolving).try_acquire_owned().map_err(|_| Reason::Timeout)?;
        let asked = host.to_owned();
        let lookup = tokio::task::spawn_blocking(move || {
            let addresses = crate::gateway::system_lookup(&asked, port);
            drop(slot);
            addresses
        });
        lookup.await.map_err(|_| Reason::Connection)?.map_err(|_| Reason::Connection)?
    };
    // `localhost` and the names under it are this computer's by their
    // name, which is how the trusted core gives such a channel the
    // loopback address space and this process counts it a secure context:
    // an answer that leads anywhere else is refused whole, before any of
    // it is judged or reached (finding P09-2 of the security review of 3
    // December 2026; the engine's `judge_answer`, TODO-7587).
    if neoteletext_local_access::judge_answer(host, answer.iter().map(SocketAddr::ip)).is_err() {
        settings.log.record(host, port, LocalOutcome::Refused);
        return Err(Reason::LocalRefused);
    }
    Ok(answer)
}

/// Asks the proxy at the other end of `socket` for a tunnel to the checked
/// `destination`, written as its address, never a name (DEC-637 version
/// 4: `CONNECT 203.0.113.7:443`, SOCKS5 address types 1 and 4), with the
/// engine's own requests and readers (its REQ-WEB-032, REQ-521); the bytes
/// returned are the host's first, read with the proxy's answer.
async fn tunnel(socket: &mut TcpStream, kind: ProxyKind, destination: SocketAddr) -> Result<Vec<u8>, Reason> {
    let host = destination.ip().to_string();
    let (host, port) = (host.as_str(), destination.port());
    let failed = |_: io::Error| Reason::Proxy;
    let mut request = [0_u8; MAX_PROXY_REQUEST];
    match kind {
        ProxyKind::Http => {
            let length = write_connect(host, port, &mut request).map_err(|_| Reason::Proxy)?;
            socket.write_all(request.get(..length).unwrap_or_default()).await.map_err(failed)?;
            let mut collector = HeadCollector::default();
            let mut head = vec![0_u8; MAX_CONNECT_REPLY];
            let mut chunk = [0_u8; CONNECT_READ];
            loop {
                let count = socket.read(&mut chunk).await.map_err(failed)?;
                if count == 0 {
                    return Err(Reason::Proxy);
                }
                let input = chunk.get(..count).unwrap_or_default();
                if let Some(used) = read_connect_reply(&mut collector, &mut head, input).map_err(|_| Reason::Proxy)? {
                    return Ok(input.get(used..).unwrap_or_default().to_vec());
                }
            }
        }
        ProxyKind::Socks5 => {
            socket.write_all(&SOCKS_GREETING).await.map_err(failed)?;
            let mut choice = [0_u8; 2];
            socket.read_exact(&mut choice).await.map_err(failed)?;
            read_socks_choice(choice).map_err(|_| Reason::Proxy)?;
            let length = write_socks_connect(host, port, &mut request).map_err(|_| Reason::Proxy)?;
            socket.write_all(request.get(..length).unwrap_or_default()).await.map_err(failed)?;
            let mut reply = [0_u8; SOCKS_MAX_REPLY];
            let mut start = [0_u8; 5];
            socket.read_exact(&mut start).await.map_err(failed)?;
            let total = socks_reply_length(start).map_err(|_| Reason::Proxy)?;
            reply.get_mut(..start.len()).ok_or(Reason::Proxy)?.copy_from_slice(&start);
            socket.read_exact(reply.get_mut(start.len()..total).ok_or(Reason::Proxy)?).await.map_err(failed)?;
            read_socks_reply(reply.get(..total).unwrap_or_default()).map_err(|_| Reason::Proxy)?;
            Ok(Vec::new())
        }
    }
}

/// A socket to `host` and `port` for the page `page`:
/// direct, to an address the page may ask, or a tunnel the proxy opened.
async fn reach(settings: &Settings, resolving: &Arc<Semaphore>, host: &str, port: u16, page: Asker) -> Result<(Prefixed<TcpStream>, Option<IpAddr>), Reason> {
    // Through a proxy as direct, the name is judged and resolved here and
    // every address checked (DEC-637 version 4): the proxy is then asked
    // for the checked address, never the name, which stays for TLS's
    // server name, the certificate and `Host`.
    let targets = resolve(settings, resolving, host, port).await?;
    // An answer that holds any address refused is refused whole, not
    // skipped to the next address (REQ-7480): a name that gives a public
    // address beside a local one is no name to trust.
    let mut refused = None;
    for target in &targets {
        if let Some(reason) = settings.refusal(target.ip(), target.port(), page) {
            refused.get_or_insert(reason);
        }
    }
    if let Some(reason) = refused {
        return Err(reason);
    }
    let gateway = settings.gateway();
    // The gateway's connect step (DEC-7470), one call, on a thread of its
    // own since it blocks; then, through a proxy, the tunnel to the first
    // checked address within the opening's deadline.
    if gateway.proxied() {
        let destination = *targets.first().ok_or(Reason::Connection)?;
        let step = Arc::clone(&gateway);
        let (socket, kind) = tokio::task::spawn_blocking(move || step.connect_proxy(destination, Purpose::PageLoad))
            .await
            .map_err(|_| Reason::Proxy)?
            .map_err(|_| Reason::Proxy)?;
        socket.set_nonblocking(true).map_err(|_| Reason::Proxy)?;
        let mut socket = TcpStream::from_std(socket).map_err(|_| Reason::Proxy)?;
        let early = tunnel(&mut socket, kind, destination).await?;
        return Ok((Prefixed { early, taken: 0, inner: socket }, Some(destination.ip())));
    }
    for target in targets.into_iter().take(MAX_ATTEMPTS) {
        let step = Arc::clone(&gateway);
        let made = tokio::task::spawn_blocking(move || step.connect_tcp_to(target, Purpose::PageLoad)).await.map_err(|_| Reason::Connection)?;
        let reached = match made {
            Ok(reached) => reached,
            // The step's own check refused what the front allowed.
            Err(ReachError::Refused { .. }) => return Err(Reason::LocalRefused),
            Err(_) => continue,
        };
        reached.socket.set_nonblocking(true).map_err(|_| Reason::Connection)?;
        let socket = TcpStream::from_std(reached.socket).map_err(|_| Reason::Connection)?;
        // The address reached is checked as the address asked was.
        let peer = reached.peer.ip();
        // Logged once, when it differs from the address asked.
        let refusal = if peer == target.ip() { failure(settings.access(peer, page)) } else { settings.refusal(peer, port, page) };
        if let Some(reason) = refusal {
            return Err(reason);
        }
        return Ok((Prefixed { early: Vec::new(), taken: 0, inner: socket }, Some(peer)));
    }
    Err(Reason::Connection)
}

/// Opens a connection to `host` and `port`, with TLS when `secure` as
/// `tls_use` has it, for a page `page`, all within the one deadline.
pub(crate) async fn open(
    settings: &Settings,
    resolving: &Arc<Semaphore>,
    secure: bool,
    host: &str,
    port: u16,
    page: Asker,
    tls_use: TlsUse,
) -> Result<Opened, Reason> {
    let opening = async {
        let (socket, peer) = reach(settings, resolving, host, port, page).await?;
        socket.inner.set_nodelay(true).map_err(|_| Reason::Connection)?;
        if !secure {
            return Ok(Opened { stream: Stream::Plain(socket), http2: false, peer });
        }
        let name = rustls::pki_types::ServerName::try_from(host.to_owned()).map_err(|_| Reason::Address)?;
        let stream = tokio_rustls::TlsConnector::from(settings.tls(tls_use)).connect(name, socket).await.map_err(|error| {
            // A certificate refused, or any other fault of TLS itself, is
            // a hard stop told apart from a socket that failed.
            if error.get_ref().is_some_and(<dyn std::error::Error + Send + Sync>::is::<rustls::Error>) { Reason::Certificate } else { Reason::Connection }
        })?;
        let http2 = stream.get_ref().1.alpn_protocol() == Some(ALPN_HTTP2);
        Ok(Opened { stream: Stream::Tls(Box::new(stream)), http2, peer })
    };
    tokio::time::timeout(settings.open_deadline, opening).await.map_err(|_| Reason::Timeout)?
}
