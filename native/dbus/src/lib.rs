//! A minimal D-Bus client (DEC-7168), written to the D-Bus Specification
//! (freedesktop.org, version 0.43): the session bus's address
//! ("Server Addresses"), SASL EXTERNAL authentication ("Authentication
//! Protocol"), the message format ("Message Protocol") and the method calls
//! and signals its callers need. The browser speaks D-Bus only on Linux,
//! and only from its unconfined processes: the chooser, for the desktop
//! portal's `FileChooser` and `Settings`; the broker, for the Secret
//! Service that keeps the viewer key file's sealing key; and the launcher
//! and the broker, for the one notification that says X11 is not
//! supported (DEC-7604); and the broker on the system bus, for
//! RealtimeKit, which gives the sound path's threads real-time precedence
//! when the kernel will not at the broker's own call (DEC-8106).
//!
//! Everything read from the bus is untrusted: a message is at most
//! [`MAX_MESSAGE_BYTES`], a signature at most [`MAX_SIGNATURE_BYTES`] and
//! nested at most [`MAX_DEPTH`] containers deep, decodes to at most
//! [`MAX_DECODED_NODES_PER_BYTE`] values a byte, and every string, padding
//! byte and header field is checked as the specification says it must be.
//! The decoder is fuzzed (`native/fuzz`, `dbus_message`).
//!
//! It passes no file descriptors, serves no objects and keeps no state but
//! one connection's serial number, the signals it expects, and those of
//! them that came in while a reply was awaited.

// No panicking constructs: this crate reads what any process of the user's
// on the session bus may send. The same list is in each such crate;
// scripts/check.sh checks that they agree.
#![deny(
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]

mod address;
#[cfg(unix)]
mod connection;
mod error;
mod message;
#[cfg(unix)]
mod notification;
mod value;
mod wire;

pub use address::{Address, parse_addresses};
#[cfg(unix)]
pub use connection::{CALL_TIMEOUT, Connection, MAX_EXPECTED_SIGNALS, MAX_WAITING_SIGNALS};
pub use error::Error;
pub use message::{Kind, MAX_MESSAGE_BYTES, Message};
#[cfg(unix)]
pub use notification::{NOTIFY_SIGNATURE, critical_notification, notify_critical};
pub use value::{
    MAX_ARRAY_DEPTH, MAX_DECODED_NODES_PER_BYTE, MAX_DEPTH, MAX_SIGNATURE_BYTES, MAX_STRUCT_DEPTH, Type, Value, nodes, parse_signature, valid_object_path, wipe,
};
