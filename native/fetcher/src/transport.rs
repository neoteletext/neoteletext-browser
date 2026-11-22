//! The engine's network port over the operating system's sockets, plain
//! or with Transport Layer Security (requirement 5.8; decision 41 chose
//! `rustls`), trusting Mozilla's root certificates. A connection is opened
//! on a thread of its own: the name is resolved, each of its addresses
//! tried, the proxy's tunnel asked for and the handshake completed there,
//! blocking, while the loop goes on and reads the outcome through
//! [`Transport::state`], as the engine's port expects. One deadline, the
//! engine's connect limit, bounds the whole opening, however a server or
//! proxy spaces its bytes, and closing a connection still opening shuts
//! its socket, so its thread ends then (finding F-63). Once open, another
//! thread reads the socket, blocking, and wakes the fetcher's loop the
//! moment bytes arrive, so the loop sleeps until something happens and
//! never waits on one socket while another has data (REQ-INT-135); and a
//! third writes to it, so the loop never waits on a socket the network
//! does not drain, and counts what it has not yet written (REQ-RCH-035).
//!
//! Every connection shares one TLS configuration (REQ-RCH-014, requirement
//! 18.33): a reconnection to a server resumes the session of the last
//! connection to it where the server allows, saving a round trip, and no
//! early data (TLS 0-RTT) is ever sent, since an input message in it could
//! be replayed. TCP Fast Open is never used: the standard library does not
//! offer it.
//!
//! A server on this computer or the local network is reached only when
//! the list of `--allow-local-ips` allows its address (the browser's
//! DEC-7466, by the one rule of `crate::web::local::local_access`, which
//! the web client uses too): each address a name resolves to is checked
//! before any connection to it is made, so such a server never sees the
//! handshake, or a TLS hello naming a host of the channel's choosing, and
//! each is logged for the trusted core. The engine checks the peer again
//! once the connection is open, by its own list of at most four exact
//! addresses (`agent_config`).
//!
//! With a proxy (requirement 19.10), every connection is a tunnel the
//! proxy opens, asked for by the engine's encoding before TLS starts, so
//! TLS runs end to end; a proxy that refuses fails the connection, and
//! nothing goes direct instead.
//!
//! The reading of an open connection, the TLS start and the configuration
//! are the engine's `neoteletext-transport`, which its own programs use.
//! The opening's one deadline, its address checks and its cancelling, and
//! the writer thread, are this process's alone (the engine's DEC-1906).

use std::net::SocketAddr;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use neoteletext_transport::{CONNECT_TIMEOUT, client_config, mozilla_roots};
use neoteletext_web::port::ConnectionId;
use neoteletext_web::proxy::Proxy;
use neoteletext_web::url::IpAddress;
use protocol::fetcher::CertificateProblem;
use protocol::local_access::{LocalAccess, LocalAccessRecord, LocalKind, LocalOutcome};

use crate::web::local::{Access, local_access, space_of};

mod cancel;
mod connection;
mod opening;
mod port;
mod shared;
mod writer;

use cancel::Cancel;
use shared::StreamLink;
pub(crate) use shared::{PushRequest, Shared, SharedConnection};
use writer::Outgoing;

/// How long a connection may take to open, from the name's resolution to
/// the end of its proxy's tunnel and TLS handshake: the engine's connect
/// limit, which the agent's own timer keeps too.
const CONNECT_DEADLINE: Duration = CONNECT_TIMEOUT;
/// How long a write to an open connection may block: the same limit.
const WRITE_TIMEOUT: Duration = CONNECT_DEADLINE;
/// The most names a fetcher resolves at once (finding F-62's residual,
/// TODO-1277): one for each connection it holds, the fetch, push and live
/// connections. The system's resolver cannot be interrupted, so a
/// resolution outlives its connection's deadline on a thread of its own
/// until the resolver gives up; a name whose servers never answer, tried
/// again at the agent's rate, held a thread more at every try. A
/// resolution beyond this fails at once, as one out of time.
pub(crate) const MAX_RESOLVING: usize = 3;

/// Wakes the fetcher's loop.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// The most local access records a tab's transport holds for the trusted
/// core between two times the loop sends them: a page that makes its
/// channel's connections fail over and over cannot grow them; past it,
/// they are counted and the count goes with the next record sent
/// (DEC-7466 item 4).
const MAX_PENDING_LOCAL_RECORDS: usize = 32;

/// The local access a tab's connections are opened under (the browser's
/// DEC-7466), as the trusted core gave it, and the record of each
/// connection asked for to an address on this computer or the local
/// network, for the trusted core's log. A clone shares the record.
#[derive(Clone, Default)]
pub struct LocalReach {
    access: Option<Arc<LocalAccess>>,
    log: Arc<Mutex<LocalLog>>,
    lookups: Arc<crate::gateway::Lookups>,
}

/// What a host is to a page load, before any lookup.
pub(crate) enum Judged {
    /// An address written out, judged as any is when connected.
    Address(std::net::IpAddr),
    /// A name to resolve.
    Resolve,
    /// Refused before any lookup, and recorded (REQ-7478).
    Refused,
    /// Past the bound on new names (REQ-7482).
    Busy,
}

#[derive(Default)]
struct LocalLog {
    records: Vec<LocalAccessRecord>,
    unwritten: u32,
}

impl LocalReach {
    /// The reach of a tab whose browser was started with `access`, none
    /// when it was started without the flag.
    #[must_use]
    pub fn new(access: Option<&LocalAccess>) -> Self {
        Self { access: access.cloned().map(Arc::new), log: Arc::default(), lookups: Arc::default() }
    }

    /// The same local access, with a record of its own: another tab's.
    #[must_use]
    pub fn for_another_tab(&self) -> Self {
        Self { access: self.access.clone(), log: Arc::default(), lookups: Arc::clone(&self.lookups) }
    }

    /// What `host` is before any lookup, by the one rule; a name refused
    /// is recorded with `port`.
    pub(crate) fn judge(&self, host: &str, port: u16) -> Judged {
        match crate::web::local::judge_host(host, self.access.as_deref()) {
            crate::web::local::HostCheck::Address(ip) => Judged::Address(ip),
            crate::web::local::HostCheck::Refused(_) => {
                let shown = if host.len() > protocol::local_access::MAX_TARGET_BYTES {
                    String::from("(a name too long to log)")
                } else {
                    protocol::clean(host, protocol::local_access::MAX_TARGET_BYTES)
                };
                self.record(shown, port, LocalOutcome::LocalName);
                Judged::Refused
            }
            crate::web::local::HostCheck::Resolve if !self.lookups.admit(host, Instant::now()) => Judged::Busy,
            crate::web::local::HostCheck::Resolve => Judged::Resolve,
        }
    }

    /// Whether `target` may not be connected to, by the one rule for the
    /// browser's own fetch of a channel's files; an address on this
    /// computer or the local network is recorded either way.
    pub(crate) fn refuses(&self, target: SocketAddr) -> bool {
        let access = local_access(self.access.as_deref(), None, target.ip());
        if space_of(target.ip()) != protocol::web::AddressSpace::Public {
            let outcome = match access {
                Access::Public | Access::Allowed => LocalOutcome::Allowed,
                Access::NoFlag => LocalOutcome::NoFlag,
                Access::NotListed => LocalOutcome::NotListed,
                Access::NeedsLocalNetwork | Access::NeedsThisDevice => LocalOutcome::NeedsPermission,
                Access::Refused => LocalOutcome::Refused,
            };
            self.record(target.ip().to_string(), target.port(), outcome);
        }
        !access.is_reached()
    }

    /// Records a page load's local access request.
    pub(crate) fn record(&self, target: String, port: u16, outcome: LocalOutcome) {
        let mut log = self.log.lock().unwrap_or_else(PoisonError::into_inner);
        if log.records.len() >= MAX_PENDING_LOCAL_RECORDS {
            log.unwritten = log.unwritten.saturating_add(1);
            return;
        }
        let unwritten = std::mem::take(&mut log.unwritten);
        log.records.push(LocalAccessRecord { target, port, kind: LocalKind::PageLoad, outcome, unwritten });
    }

    /// The records since this was last asked.
    pub fn take_records(&self) -> Vec<LocalAccessRecord> {
        std::mem::take(&mut self.log.lock().unwrap_or_else(PoisonError::into_inner).records)
    }

    /// The local access itself.
    pub(crate) fn access(&self) -> Option<&LocalAccess> {
        self.access.as_deref()
    }
}

/// One open connection.
struct Connection {
    /// The reader thread and what it read, plain or through TLS.
    stream: neoteletext_transport::Connection,
    /// The writer thread, which writes everything sent once the
    /// connection is open, the TLS records of alerts among it, in order.
    outgoing: Outgoing,
    peer: IpAddress,
}

/// A connection did not open; the port is not told why (the engine's
/// agent treats every failure alike), only whether the proxy is to blame,
/// whether the certificate was refused (`certificate-errors.md`), and
/// whether an address was refused as local, and whether the opening ran
/// out of its deadline.
#[derive(Default)]
struct Failure {
    proxy: bool,
    certificate: Option<CertificateProblem>,
    local: bool,
    /// The opening ran out of [`CONNECT_DEADLINE`], or a resolution could
    /// not start for [`MAX_RESOLVING`]: the channel did not answer in time,
    /// which is not a certificate's fault (TODO-1277).
    timed_out: bool,
    /// It was to be a stream of the channel's shared connection, and none
    /// is available, for this reason: the agent opens its own HTTP/1.1
    /// connection instead (REQ-6989 item 5).
    no_stream: Option<String>,
}

/// What a connection's thread opened.
enum Opened {
    /// A connection of the tab's own, over TCP.
    Own(Connection),
    /// A stream of the channel's shared HTTP/3 connection, answered.
    Stream(StreamLink),
}

/// The kind of a failed secure handshake, from the TLS library's error
/// (`certificate-errors.md` section 3).
fn certificate_problem(error: &std::io::Error) -> CertificateProblem {
    use rustls::CertificateError as Certificate;
    match error.get_ref().and_then(|inner| inner.downcast_ref::<rustls::Error>()) {
        Some(rustls::Error::InvalidCertificate(certificate)) => match certificate {
            Certificate::Expired | Certificate::ExpiredContext { .. } => CertificateProblem::Expired,
            Certificate::NotValidYet | Certificate::NotValidYetContext { .. } => CertificateProblem::NotYetValid,
            Certificate::UnknownIssuer => CertificateProblem::UnknownIssuer,
            Certificate::NotValidForName | Certificate::NotValidForNameContext { .. } => CertificateProblem::WrongHost,
            Certificate::Revoked => CertificateProblem::Revoked,
            _ => CertificateProblem::Invalid,
        },
        _ => CertificateProblem::Handshake,
    }
}

/// A connection as the loop sees it.
enum Link {
    /// Being opened on its thread, which sends the outcome here, and
    /// which closing shuts.
    Connecting(Receiver<Result<Opened, Failure>>, Cancel),
    Open(Connection),
    /// The push connection as a stream of the channel's shared HTTP/3
    /// connection (REQ-6989).
    Stream(StreamLink),
    Failed,
}

/// The fetch, push and live connections.
pub struct Tcp {
    fetch: Option<Link>,
    push: Option<Link>,
    live: Option<Link>,
    tls: Arc<rustls::ClientConfig>,
    wake: Wake,
    /// Every connection goes through it, if set.
    proxy: Option<Proxy>,
    /// The proxy failed a connection since this was last asked.
    proxy_failed: bool,
    /// A certificate was refused since this was last asked, and why.
    refused: Option<CertificateProblem>,
    /// The local access connections are opened under, and their record.
    allowed_local: LocalReach,
    /// An address was refused as local since this was last asked.
    local_refused: bool,
    /// An opening ran out of its deadline since this was last asked.
    timed_out: bool,
    /// How many names are being resolved, of at most [`MAX_RESOLVING`].
    resolving: Arc<AtomicUsize>,
    /// The channel's shared HTTP/3 connection, in a process that may have
    /// one (REQ-6989).
    shared: SharedConnection,
    /// The request of the push stream the agent asked for, until the push
    /// connection is next opened, which is then that stream.
    stream_request: Option<PushRequest>,
    /// No stream was available for the push connection since this was last
    /// asked, and why.
    no_stream: Option<String>,
}

impl Tcp {
    pub fn new(wake: Wake, proxy: Option<Proxy>, allowed_local: LocalReach) -> Self {
        Self::with_roots(mozilla_roots(), wake, proxy, allowed_local)
    }

    /// The transport trusting `roots`: Mozilla's, or a test's own.
    pub(crate) fn with_roots(roots: rustls::RootCertStore, wake: Wake, proxy: Option<Proxy>, allowed_local: LocalReach) -> Self {
        Self {
            fetch: None,
            push: None,
            live: None,
            tls: Arc::new(client_config(roots)),
            wake,
            proxy,
            proxy_failed: false,
            refused: None,
            allowed_local,
            local_refused: false,
            timed_out: false,
            resolving: Arc::new(AtomicUsize::new(0)),
            shared: None,
            stream_request: None,
            no_stream: None,
        }
    }

    /// The transport with the process's shared connection, on which its
    /// push connection may be a stream (REQ-6989). A transport with a
    /// proxy never uses it: nothing goes direct (requirement 19.10).
    #[must_use]
    pub(crate) fn sharing(mut self, shared: SharedConnection) -> Self {
        self.shared = if self.proxy.is_some() { None } else { shared };
        self
    }

    /// Whether the push connection may be asked for as a stream now: the
    /// process has a shared connection, and no failure of it is remembered.
    pub fn streams_usable(&self) -> bool {
        self.shared.as_ref().is_some_and(|shared| shared.usable())
    }

    /// The agent asked for its push connection as a stream with `request`:
    /// the next opening of the push connection is that stream's.
    pub(crate) fn ask_stream(&mut self, request: PushRequest) {
        self.stream_request = Some(request);
    }

    /// The server's answer to the push stream's request, once: the status
    /// and the subprotocol it chose, for the agent to judge.
    pub fn take_stream_answer(&mut self) -> Option<(u16, Option<Vec<u8>>)> {
        match &mut self.push {
            Some(Link::Stream(link)) => link.answer.take(),
            _ => None,
        }
    }

    /// The push connection failed to open: why, when it was asked for as
    /// a stream and none was available. When it was the tab's own TCP
    /// connection that failed, the channel's server could not be reached
    /// over TCP either, so a failure of the shared connection remembered
    /// says nothing of the path's UDP and is forgotten (REQ-6989 item 5).
    pub fn push_failed(&mut self) -> Option<String> {
        let no_stream = self.no_stream.take();
        if no_stream.is_none()
            && let Some(shared) = &self.shared
        {
            shared.forget_failure();
        }
        no_stream
    }

    /// Whether an address was refused as local since this was last asked.
    pub fn take_local_refusal(&mut self) -> bool {
        std::mem::take(&mut self.local_refused)
    }

    /// The tab's local access, and the record of what its connections
    /// asked.
    pub fn local_reach(&self) -> &LocalReach {
        &self.allowed_local
    }

    /// Whether the proxy failed a connection since this was last asked.
    pub fn take_proxy_failure(&mut self) -> bool {
        std::mem::take(&mut self.proxy_failed)
    }

    /// Whether an opening ran out of its deadline since this was last
    /// asked.
    pub fn take_timeout(&mut self) -> bool {
        std::mem::take(&mut self.timed_out)
    }

    /// The certificate refused since this was last asked, and why.
    pub fn take_certificate_refusal(&mut self) -> Option<CertificateProblem> {
        self.refused.take()
    }

    fn connection(&mut self, connection: ConnectionId) -> &mut Option<Link> {
        match connection {
            ConnectionId::Fetch => &mut self.fetch,
            ConnectionId::Push => &mut self.push,
            ConnectionId::Live => &mut self.live,
        }
    }

    /// The connection, once its thread has reported; the proxy's failure
    /// is noted here.
    fn settle(&mut self, connection: ConnectionId) -> &mut Option<Link> {
        let mut proxy_failed = false;
        let mut refused = None;
        let mut local_refused = false;
        let mut timed_out = false;
        let mut no_stream = None;
        let slot = self.connection(connection);
        if let Some(Link::Connecting(outcome, _)) = slot {
            match outcome.try_recv() {
                Ok(Ok(Opened::Own(open))) => *slot = Some(Link::Open(open)),
                Ok(Ok(Opened::Stream(stream))) => *slot = Some(Link::Stream(stream)),
                Ok(Err(failure)) => {
                    proxy_failed = failure.proxy;
                    refused = failure.certificate;
                    local_refused = failure.local;
                    timed_out = failure.timed_out;
                    no_stream = failure.no_stream;
                    *slot = Some(Link::Failed);
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => *slot = Some(Link::Failed),
            }
        }
        self.proxy_failed |= proxy_failed;
        self.refused = refused.or(self.refused);
        self.local_refused |= local_refused;
        self.timed_out |= timed_out;
        self.no_stream = no_stream.or(self.no_stream.take());
        self.connection(connection)
    }
}

/// What a connection's thread opens it with.
struct Opener {
    tls: Arc<rustls::ClientConfig>,
    proxy: Option<Proxy>,
    allowed: LocalReach,
    wake: Wake,
    cancel: Cancel,
    /// When the whole opening must be done by: `CONNECT_DEADLINE` from
    /// its start.
    until: Instant,
    /// The fetcher's count of names being resolved.
    resolving: Arc<AtomicUsize>,
}

#[cfg(test)]
mod tests;
