//! The connector channel on macOS and Linux (DEC-7502 items 1 and 6): a
//! local-domain socket pair, whose answers carry the connected socket as a
//! descriptor (`SCM_RIGHTS`).

use std::io::{self, Read as _, Write as _};
use std::net::{TcpStream, UdpSocket};
use std::os::fd::{AsRawFd as _, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::{Mutex, PoisonError};

use super::{receive, send, take_inherited};
use crate::broker::{HEADER_BYTES, header};

/// A socket the broker connected, to hand over.
#[derive(Debug)]
pub(crate) enum Handed {
    /// A TCP connection.
    Tcp(TcpStream),
    /// A UDP socket connected to one peer.
    Udp(UdpSocket),
}

/// Reads one frame of at most `max` bytes from `stream`, and the
/// descriptors that came with its first byte.
fn read_frame(stream: &UnixStream, max: usize) -> io::Result<(u8, Vec<u8>, Vec<OwnedFd>)> {
    let mut head = [0_u8; HEADER_BYTES];
    let descriptors = receive(stream, &mut head)?;
    let (kind, length) = header(head, max)?;
    let mut payload = Vec::with_capacity(length);
    let mut stream = stream;
    (&mut stream).take(length as u64).read_to_end(&mut payload)?;
    if payload.len() != length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok((kind, payload, descriptors))
}

/// The broker's end of a helper's connector channel.
#[derive(Debug)]
pub(crate) struct ConnectorEnd {
    stream: UnixStream,
    /// Held while an answer is written, so two answers never interleave.
    writing: Mutex<()>,
}

/// The broker's reader of a connector channel.
pub(crate) struct ConnectorReader(UnixStream);

impl ConnectorReader {
    /// One request's frame. A request carries no descriptor: one sent with
    /// it is refused, closed, as a fault of the helper's.
    pub(crate) fn read_frame(&mut self, max: usize) -> io::Result<(u8, Vec<u8>)> {
        let (kind, payload, descriptors) = read_frame(&self.0, max)?;
        if !descriptors.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "a request with a descriptor"));
        }
        Ok((kind, payload))
    }
}

impl ConnectorEnd {
    /// The broker's end, of a pair it made.
    pub(crate) fn new(stream: UnixStream) -> Self {
        Self { stream, writing: Mutex::new(()) }
    }

    /// A reader of the requests, on a handle of its own.
    pub(crate) fn reader(&self) -> io::Result<ConnectorReader> {
        Ok(ConnectorReader(self.stream.try_clone()?))
    }

    /// Writes the answer `bytes`, with the socket `handed` attached.
    pub(crate) fn send(&self, bytes: &[u8], handed: Option<&Handed>) -> io::Result<()> {
        let _writing = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        match handed {
            Some(Handed::Tcp(socket)) => send(&self.stream, bytes, &[socket.as_raw_fd()]),
            Some(Handed::Udp(socket)) => send(&self.stream, bytes, &[socket.as_raw_fd()]),
            None => (&self.stream).write_all(bytes),
        }
    }
}

/// The helper's end of its connector channel.
#[derive(Debug)]
pub(crate) struct ClientEnd {
    stream: UnixStream,
}

/// What came with an answer: the socket's descriptor.
#[derive(Debug)]
pub(crate) struct Received(OwnedFd);

impl Received {
    /// The socket as a TCP connection.
    #[allow(clippy::unnecessary_wraps, reason = "fallible on Windows, where the socket is made from its description")]
    pub(crate) fn tcp(self, _info: &[u8]) -> io::Result<TcpStream> {
        Ok(TcpStream::from(self.0))
    }

    /// The socket as a connected UDP socket.
    #[allow(clippy::unnecessary_wraps, reason = "fallible on Windows, where the socket is made from its description")]
    pub(crate) fn udp(self, _info: &[u8]) -> io::Result<UdpSocket> {
        Ok(UdpSocket::from(self.0))
    }
}

impl ClientEnd {
    /// The helper's end of a pair a test made.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn new(stream: UnixStream) -> Self {
        Self { stream }
    }

    /// The end the broker started this process with, by the descriptor
    /// number `value` names; one that is not a socket was not set up by a
    /// broker.
    pub(crate) fn inherited(value: &str) -> io::Result<Self> {
        let number = value.parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "no descriptor"))?;
        let stream = UnixStream::from(take_inherited(number)?);
        stream.peer_addr().map_err(|_| io::Error::other("the connector channel is not a socket"))?;
        Ok(Self { stream })
    }

    /// Another handle on it, for the thread that reads the answers.
    pub(crate) fn try_clone(&mut self) -> io::Result<Self> {
        Ok(Self { stream: self.stream.try_clone()? })
    }

    /// Writes a request whole.
    pub(crate) fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.write_all(bytes)
    }

    /// One answer's frame, and the socket that came with it, if one did.
    pub(crate) fn read_answer(&mut self, max: usize) -> io::Result<(u8, Vec<u8>, Option<Received>)> {
        let (kind, payload, descriptors) = read_frame(&self.stream, max)?;
        let mut descriptors = descriptors.into_iter();
        let received = descriptors.next().map(Received);
        if descriptors.next().is_some() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "an answer with more than one socket"));
        }
        Ok((kind, payload, received))
    }
}
