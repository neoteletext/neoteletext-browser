//! A network process's side of its connector channel (DEC-7502 item 7):
//! the only way it obtains a socket. Several requests may be under way;
//! each is written under a lock, and one thread reads the answers and
//! hands each to its waiter by number.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};
use std::time::Instant;

use super::server::MAX_CONNECTS_UNDER_WAY;
use super::{Answer, CONNECTOR_VARIABLE, MAX_CONNECT_ANSWER, Purpose, Refusal, Request, Transport, decode_answer, encode_request};
#[cfg(unix)]
use crate::unix::{ClientEnd, Received};
#[cfg(windows)]
use crate::windows::{ClientEnd, Received};

/// Why a connection was not made.
#[derive(Debug)]
pub enum Failed {
    /// The broker refused it, and why.
    Refused(Refusal),
    /// Not answered by the deadline.
    TimedOut,
    /// This process has no connector channel, or it broke.
    NoChannel(String),
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(refusal) => write!(f, "the broker refused the connection: {refusal}"),
            Self::TimedOut => f.write_str("the broker did not answer in time"),
            Self::NoChannel(why) => write!(f, "no connection to the broker: {why}"),
        }
    }
}

/// An answer as its waiter takes it.
type Delivered = (Answer, Option<Received>);
/// The waiters, by their request's number.
type Waiting = Arc<Mutex<HashMap<u32, mpsc::SyncSender<Delivered>>>>;

/// The connector channel of this process.
pub struct Connector {
    writer: Mutex<ClientEnd>,
    waiting: Waiting,
    next: AtomicU32,
    /// Set when the reader ends: every later request fails at once.
    broken: Arc<Mutex<Option<String>>>,
}

impl fmt::Debug for Connector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Connector")
    }
}

static CONNECTOR: OnceLock<Result<Connector, String>> = OnceLock::new();

/// The connector channel the broker started this process with.
///
/// # Errors
/// When this process was started with none.
pub fn connector() -> Result<&'static Connector, Failed> {
    CONNECTOR.get_or_init(Connector::from_parent).as_ref().map_err(|why| Failed::NoChannel(why.clone()))
}

/// Gives this process a connector served by a thread of its own by
/// `grant`, as the broker serves a helper's, in place of one inherited:
/// for the tests of a library that connects through [`connector`] in the
/// test's own process, which no broker started (the release tool's tests
/// of the updater's client). Another call, or a connector already taken,
/// leaves the first.
///
/// Only with the `test-support` feature, which only tests turn on: no
/// shipped program holds it.
///
/// # Errors
/// When the channel cannot be made.
#[cfg(all(unix, feature = "test-support"))]
pub fn serve_this_process(grant: super::Grant) -> io::Result<()> {
    if CONNECTOR.get().is_some() {
        return Ok(());
    }
    let (ours, theirs) = std::os::unix::net::UnixStream::pair()?;
    super::server::serve(crate::unix::ConnectorEnd::new(theirs), "test", grant);
    let connector = Connector::over(ClientEnd::new(ours)).map_err(|error| error.to_string());
    let _ = CONNECTOR.set(connector);
    Ok(())
}

impl Connector {
    fn from_parent() -> Result<Self, String> {
        let value = std::env::var(CONNECTOR_VARIABLE).map_err(|_| String::from("this process was started with no connector channel"))?;
        let end = ClientEnd::inherited(&value).map_err(|error| error.to_string())?;
        Self::over(end).map_err(|error| error.to_string())
    }

    /// The connector over `end`, its reader started.
    fn over(mut end: ClientEnd) -> io::Result<Self> {
        let mut reader = end.try_clone()?;
        let waiting: Waiting = Arc::default();
        let broken = Arc::new(Mutex::new(None));
        let (heard, ended) = (Arc::clone(&waiting), Arc::clone(&broken));
        std::thread::spawn(move || {
            let why = loop {
                let (kind, payload, received) = match reader.read_answer(MAX_CONNECT_ANSWER) {
                    Ok(read) => read,
                    Err(error) => break error.to_string(),
                };
                let answer = match decode_answer(kind, &payload) {
                    Ok(answer) => answer,
                    Err(error) => break error.to_string(),
                };
                let id = match &answer {
                    Answer::Connected { id, .. } | Answer::Resolved { id, .. } | Answer::Refused { id, .. } => *id,
                };
                // A waiter that gave up is gone, and a socket for it is
                // closed here, unread.
                let waiter = heard.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
                if let Some(waiter) = waiter {
                    let _ = waiter.try_send((answer, received));
                }
            };
            *ended.lock().unwrap_or_else(PoisonError::into_inner) = Some(why);
            // Every waiter hears that no answer will come.
            heard.lock().unwrap_or_else(PoisonError::into_inner).clear();
        });
        Ok(Self { writer: Mutex::new(end), waiting, next: AtomicU32::new(0), broken })
    }

    /// Asks the broker and waits for its answer until `until`.
    fn answer(&self, transport: Transport, purpose: Purpose, host: &str, port: u16, until: Instant) -> Result<Delivered, Failed> {
        if let Some(why) = self.broken.lock().unwrap_or_else(PoisonError::into_inner).clone() {
            return Err(Failed::NoChannel(why));
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let bytes = encode_request(&Request { id, transport, purpose, host: host.to_owned(), port }).map_err(|_| Failed::Refused(Refusal::NotThisHelpers))?;
        let (waiter, answer) = mpsc::sync_channel(1);
        {
            let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
            if waiting.len() >= MAX_CONNECTS_UNDER_WAY {
                return Err(Failed::Refused(Refusal::Busy));
            }
            waiting.insert(id, waiter);
        }
        if let Err(error) = self.writer.lock().unwrap_or_else(PoisonError::into_inner).write(&bytes) {
            self.waiting.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
            return Err(Failed::NoChannel(error.to_string()));
        }
        let outcome = answer.recv_timeout(until.saturating_duration_since(Instant::now()));
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner).remove(&id);
        match outcome {
            Ok((Answer::Refused { refusal, .. }, _)) => Err(Failed::Refused(refusal)),
            Ok(delivered) => Ok(delivered),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(Failed::TimedOut),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(Failed::NoChannel(self.broken.lock().unwrap_or_else(PoisonError::into_inner).clone().unwrap_or_else(|| String::from("closed"))))
            }
        }
    }

    /// Asks for a connection and waits for its answer until `until`.
    fn ask(
        &self,
        transport: Transport,
        purpose: Purpose,
        host: &str,
        port: u16,
        until: Instant,
    ) -> Result<(SocketAddr, Option<SocketAddr>, Vec<u8>, Received), Failed> {
        match self.answer(transport, purpose, host, port, until)? {
            (Answer::Connected { peer, destination, socket_info, .. }, Some(received)) => Ok((peer, destination, socket_info, received)),
            _ => Err(Failed::NoChannel(String::from("an answer without its socket"))),
        }
    }

    /// The addresses `host` resolves to, through the system resolver in the
    /// broker, which judged the name before looking it up (DEC-7502).
    ///
    /// # Errors
    /// When the broker refused the name, or did not answer by `until`.
    pub fn lookup(&self, host: &str, port: u16, until: Instant) -> Result<Vec<SocketAddr>, Failed> {
        match self.answer(Transport::Tcp, Purpose::Lookup, host, port, until)? {
            (Answer::Resolved { addresses, .. }, _) => Ok(addresses),
            _ => Err(Failed::NoChannel(String::from("a lookup answered with something else"))),
        }
    }

    /// A TCP connection to `host` and `port`, which the broker resolved,
    /// judged and connected; the address reached with it.
    ///
    /// # Errors
    /// When the broker refused it, or did not answer by `until`.
    pub fn tcp(&self, host: &str, port: u16, until: Instant) -> Result<(TcpStream, SocketAddr), Failed> {
        let (peer, _, info, received) = self.ask(Transport::Tcp, Purpose::Direct, host, port, until)?;
        Ok((received.tcp(&info).map_err(|error| Failed::NoChannel(error.to_string()))?, peer))
    }

    /// A UDP socket connected to `host` and `port` (REQ-7491), and the
    /// address it is connected to.
    ///
    /// # Errors
    /// As [`Self::tcp`].
    pub fn udp(&self, host: &str, port: u16, until: Instant) -> Result<(UdpSocket, SocketAddr), Failed> {
        let (peer, _, info, received) = self.ask(Transport::Udp, Purpose::Direct, host, port, until)?;
        Ok((received.udp(&info).map_err(|error| Failed::NoChannel(error.to_string()))?, peer))
    }

    /// A TCP connection to the proxy this process was started with, for
    /// `host` and `port` (DEC-637 version 4): the destination's checked
    /// address with it, which is what the proxy is to be asked for.
    ///
    /// # Errors
    /// As [`Self::tcp`].
    pub fn through_proxy(&self, host: &str, port: u16, until: Instant) -> Result<(TcpStream, SocketAddr), Failed> {
        let (_, destination, info, received) = self.ask(Transport::Tcp, Purpose::Proxy, host, port, until)?;
        let destination = destination.ok_or_else(|| Failed::NoChannel(String::from("a proxy's socket without its destination")))?;
        Ok((received.tcp(&info).map_err(|error| Failed::NoChannel(error.to_string()))?, destination))
    }
}

/// A connector over the helper's end of a pair, for tests of both sides.
#[cfg(all(test, unix))]
pub(crate) fn over(stream: std::os::unix::net::UnixStream) -> io::Result<Connector> {
    Connector::over(ClientEnd::new(stream))
}
