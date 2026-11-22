//! The connector channel on Windows (DEC-7502 items 1 and 6): two pipes,
//! as the interface's own channel, whose answers carry the connected
//! socket as the description `WSADuplicateSocketW` writes for the helper's
//! process, from which the helper makes its socket with `WSASocketW`.
//! Written on Linux and not yet run on Windows (DEC-7502 item 8).

#![expect(unsafe_code, reason = "the Winsock calls that share a socket with another process (requirement 10.12, DEC-7502)")]

use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::net::{TcpStream, UdpSocket};
use std::os::windows::io::{AsRawSocket as _, FromRawSocket as _};
use std::sync::{Mutex, Once, PoisonError};

use windows_sys::Win32::Networking::WinSock::{
    FROM_PROTOCOL_INFO, INVALID_SOCKET, SOCKET, WSA_FLAG_OVERLAPPED, WSADATA, WSADuplicateSocketW, WSAPROTOCOL_INFOW, WSASocketW, WSAStartup,
};

use super::handles::file_from_handle_value;
use crate::broker::connect::MAX_SOCKET_INFO;
use crate::broker::{HEADER_BYTES, header};

/// The description of a socket shared with another process.
const SOCKET_INFO_BYTES: usize = size_of::<WSAPROTOCOL_INFOW>();
const _: () = assert!(SOCKET_INFO_BYTES <= MAX_SOCKET_INFO, "an answer holds a socket's description");
/// Winsock 2.2, which every Windows since 98 has.
const WINSOCK_VERSION: u16 = 0x0202;

/// A socket the broker connected, to hand over.
#[derive(Debug)]
pub(crate) enum Handed {
    /// A TCP connection.
    Tcp(TcpStream),
    /// A UDP socket connected to one peer.
    Udp(UdpSocket),
}

impl Handed {
    fn raw(&self) -> io::Result<SOCKET> {
        let raw = match self {
            Self::Tcp(socket) => socket.as_raw_socket(),
            Self::Udp(socket) => socket.as_raw_socket(),
        };
        SOCKET::try_from(raw).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "a socket beyond the pointer's width"))
    }
}

/// Reads one frame of at most `max` bytes.
fn read_frame(reader: &mut File, max: usize) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0_u8; HEADER_BYTES];
    reader.read_exact(&mut head)?;
    let (kind, length) = header(head, max)?;
    let mut payload = Vec::with_capacity(length);
    reader.take(length as u64).read_to_end(&mut payload)?;
    if payload.len() != length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok((kind, payload))
}

/// The broker's end of a helper's connector channel.
#[derive(Debug)]
pub(crate) struct ConnectorEnd {
    reader: Mutex<Option<File>>,
    writer: Mutex<File>,
    /// The helper's process number, which a shared socket names.
    process: u32,
}

/// The broker's reader of a connector channel.
pub(crate) struct ConnectorReader(File);

impl ConnectorReader {
    /// One request's frame.
    pub(crate) fn read_frame(&mut self, max: usize) -> io::Result<(u8, Vec<u8>)> {
        read_frame(&mut self.0, max)
    }
}

impl ConnectorEnd {
    /// The broker's end: the pipe it reads, the one it writes, and the
    /// helper's process number.
    pub(crate) fn new(reader: File, writer: File, process: u32) -> Self {
        Self { reader: Mutex::new(Some(reader)), writer: Mutex::new(writer), process }
    }

    /// The reader of the requests, once.
    pub(crate) fn reader(&self) -> io::Result<ConnectorReader> {
        self.reader.lock().unwrap_or_else(PoisonError::into_inner).take().map(ConnectorReader).ok_or_else(|| io::Error::other("read already"))
    }

    /// The description of `handed` for the helper's process.
    pub(crate) fn describe(&self, handed: &Handed) -> io::Result<Vec<u8>> {
        // SAFETY: a zeroed WSAPROTOCOL_INFOW is plain data the call fills.
        let mut info: WSAPROTOCOL_INFOW = unsafe { std::mem::zeroed() };
        let socket = handed.raw()?;
        // SAFETY: a socket this process owns, alive for the call, and a
        // live structure for the description.
        if unsafe { WSADuplicateSocketW(socket, self.process, &raw mut info) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the structure is plain data of SOCKET_INFO_BYTES bytes.
        Ok(unsafe { std::slice::from_raw_parts((&raw const info).cast::<u8>(), SOCKET_INFO_BYTES) }.to_vec())
    }

    /// Writes the answer `bytes`; on Windows the socket travels in them.
    pub(crate) fn send(&self, bytes: &[u8], _handed: Option<&Handed>) -> io::Result<()> {
        let mut writer = self.writer.lock().unwrap_or_else(PoisonError::into_inner);
        writer.write_all(bytes)?;
        writer.flush()
    }
}

/// The helper's end of its connector channel.
#[derive(Debug)]
pub(crate) struct ClientEnd {
    reader: Option<File>,
    writer: Option<File>,
}

/// What came with an answer: nothing but its bytes, on Windows.
#[derive(Debug)]
pub(crate) struct Received;

static WINSOCK: Once = Once::new();

/// A socket made from the description `info` the broker wrote for this
/// process.
fn socket_from(info: &[u8]) -> io::Result<SOCKET> {
    if info.len() != SOCKET_INFO_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a socket's description"));
    }
    // Winsock is started once; the standard library starts it only for a
    // socket it makes itself.
    WINSOCK.call_once(|| {
        // SAFETY: a zeroed WSADATA is plain data the call fills.
        let mut data: WSADATA = unsafe { std::mem::zeroed() };
        // SAFETY: a live structure for the call to fill.
        let _ = unsafe { WSAStartup(WINSOCK_VERSION, &raw mut data) };
    });
    // SAFETY: a zeroed structure is plain data, filled from bytes of its
    // exact size, which the broker's `WSADuplicateSocketW` wrote.
    let mut description: WSAPROTOCOL_INFOW = unsafe { std::mem::zeroed() };
    // SAFETY: `info` holds exactly SOCKET_INFO_BYTES bytes, checked above.
    unsafe { std::ptr::copy_nonoverlapping(info.as_ptr(), (&raw mut description).cast::<u8>(), SOCKET_INFO_BYTES) };
    // SAFETY: the description is alive for the call; no group, overlapped
    // as the standard library's sockets are.
    let socket = unsafe { WSASocketW(FROM_PROTOCOL_INFO, FROM_PROTOCOL_INFO, FROM_PROTOCOL_INFO, &raw const description, 0, WSA_FLAG_OVERLAPPED) };
    if socket == INVALID_SOCKET { Err(io::Error::last_os_error()) } else { Ok(socket) }
}

#[allow(clippy::unused_self, reason = "the same calls as on Unix, where the socket is what came with the answer")]
impl Received {
    /// The socket as a TCP connection.
    pub(crate) fn tcp(self, info: &[u8]) -> io::Result<TcpStream> {
        // SAFETY: a socket just made for this process, owned by nothing else.
        Ok(unsafe { TcpStream::from_raw_socket(socket_from(info)? as u64) })
    }

    /// The socket as a connected UDP socket.
    pub(crate) fn udp(self, info: &[u8]) -> io::Result<UdpSocket> {
        // SAFETY: as above.
        Ok(unsafe { UdpSocket::from_raw_socket(socket_from(info)? as u64) })
    }
}

impl ClientEnd {
    /// The end the broker started this process with: the two inherited
    /// handle values `value` names, read then written.
    pub(crate) fn inherited(value: &str) -> io::Result<Self> {
        let (reader, writer) = value.split_once(',').ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no handles"))?;
        let handle = |text: &str| text.parse::<u64>().map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "no handle"));
        Ok(Self { reader: Some(file_from_handle_value(handle(reader)?)?), writer: Some(file_from_handle_value(handle(writer)?)?) })
    }

    /// The reading half, for the thread that reads the answers; this one
    /// keeps the writing half.
    #[allow(clippy::unnecessary_wraps, reason = "the same call as on Unix, where a handle is duplicated")]
    pub(crate) fn try_clone(&mut self) -> io::Result<Self> {
        Ok(Self { reader: self.reader.take(), writer: None })
    }

    /// Writes a request whole.
    pub(crate) fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let writer = self.writer.as_mut().ok_or_else(|| io::Error::other("no writing half"))?;
        writer.write_all(bytes)?;
        writer.flush()
    }

    /// One answer's frame; the socket is in its bytes.
    pub(crate) fn read_answer(&mut self, max: usize) -> io::Result<(u8, Vec<u8>, Option<Received>)> {
        let reader = self.reader.as_mut().ok_or_else(|| io::Error::other("no reading half"))?;
        let (kind, payload) = read_frame(reader, max)?;
        Ok((kind, payload, Some(Received)))
    }
}
