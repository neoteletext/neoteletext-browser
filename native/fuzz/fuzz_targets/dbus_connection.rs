//! The D-Bus client's reading of a bus that misbehaves: its authentication
//! line, the framing of each message from its fixed header, the reply to
//! `Hello`, `AddMatch` and a call, and the signals kept or dropped while it
//! waits. Another program on the session bus can send this connection any
//! signal, and a bus process that is not the reference one can send it
//! anything; `dbus_message` reaches only `Message::decode`.
//!
//! Each input is served by a real socket in Linux's abstract namespace, so
//! the connection runs exactly as it does against the bus. The server
//! writes the whole input at once, before the client has read a byte, so
//! that the client's early close cannot raise SIGPIPE in the server.
//!
//! Linux alone has the abstract namespace, so elsewhere the target takes
//! its input and does nothing (finding P15-1 of the security review of 3
//! December 2026, TODO-7603 section 3 step 5): the macOS gate still builds
//! every target `cargo fuzz list` names.
#![no_main]

#[cfg(target_os = "linux")]
libfuzzer_sys::fuzz_target!(|data: &[u8]| on_linux::serve(data));

#[cfg(not(target_os = "linux"))]
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let _ = data;
});

#[cfg(target_os = "linux")]
mod on_linux {
    use std::io::{Read as _, Write as _};
    use std::net::Shutdown;
    use std::os::linux::net::SocketAddrExt as _;
    use std::os::unix::net::{SocketAddr, UnixListener};
    use std::sync::OnceLock;

    use dbus::{Address, Connection, Kind, Message, Value};

    /// What one write puts into a Unix stream socket's buffer for certain,
    /// well under Linux's default send buffer (`net.core.wmem_default`).
    const MAX_SERVED: usize = 64 * 1024;
    /// The bus's answer to `AUTH EXTERNAL`: `OK` and a 32-digit server GUID.
    const OK_LINE: &[u8] = b"OK 0123456789abcdef0123456789abcdef\r\n";
    /// The service whose signal is expected, by its unique name.
    const SENDER: &str = ":1.9";
    const PATH: &str = "/org/example/Thing";
    const INTERFACE: &str = "org.example.Thing";
    const MEMBER: &str = "Done";

    fn listener() -> &'static (UnixListener, Vec<u8>) {
        static LISTENER: OnceLock<(UnixListener, Vec<u8>)> = OnceLock::new();
        LISTENER.get_or_init(|| {
            let name = format!("neoteletext-fuzz-dbus-{}", std::process::id()).into_bytes();
            let address = SocketAddr::from_abstract_name(&name).expect("an abstract name");
            (UnixListener::bind_addr(&address).expect("the fuzzing socket"), name)
        })
    }

    fn reply(serial: u32, kind: Kind, body: Vec<Value>) -> Vec<u8> {
        let message = Message {
            kind,
            flags: 0,
            serial,
            path: (kind == Kind::Signal).then(|| PATH.to_owned()),
            interface: (kind == Kind::Signal).then(|| INTERFACE.to_owned()),
            member: (kind == Kind::Signal).then(|| MEMBER.to_owned()),
            error_name: None,
            reply_serial: (kind != Kind::Signal).then_some(serial),
            destination: Some(":1.5".to_owned()),
            sender: Some(if kind == Kind::Signal { SENDER } else { "org.freedesktop.DBus" }.to_owned()),
            body,
        };
        message.encode().expect("a well-formed message")
    }

    /// One input: served by the socket, read by the connection.
    pub(super) fn serve(data: &[u8]) {
        let Some((&flags, rest)) = data.split_first() else { return };
        // Bit 0: a well-behaved start (authentication, `Hello`, `AddMatch`) so
        // that the input is the call and the wait; else the input is all of it.
        let mut served = Vec::new();
        if flags & 1 != 0 {
            served.extend_from_slice(OK_LINE);
            served.extend(reply(1, Kind::MethodReturn, vec![Value::String(":1.5".into())]));
            served.extend(reply(2, Kind::MethodReturn, Vec::new()));
            if flags & 2 != 0 {
                served.extend(reply(3, Kind::Signal, vec![Value::Uint32(0)]));
            }
        }
        served.extend_from_slice(rest);
        served.truncate(MAX_SERVED);
        let (socket, name) = listener();
        let bus_thread = std::thread::spawn(move || {
            let Ok((mut stream, _)) = socket.accept() else { return };
            let _ = stream.write_all(&served);
            let _ = stream.shutdown(Shutdown::Write);
            let mut sink = Vec::new();
            let _ = stream.read_to_end(&mut sink);
        });
        if let Ok(mut connection) = Connection::connect(&Address::Abstract(name.clone())) {
            let _ = connection.expect_signal(SENDER, PATH, INTERFACE, MEMBER);
            let _ = connection.call(Message::method_call("org.example.Thing", PATH, INTERFACE, "Go", vec![Value::String("x".into())]));
            assert!(connection.waiting_signals() <= dbus::MAX_WAITING_SIGNALS);
            let _ = connection.wait_for_signal(SENDER, PATH, INTERFACE, MEMBER);
        }
        bus_thread.join().expect("the server thread");
    }
}
