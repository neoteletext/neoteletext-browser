//! The fetcher process's logic, for its binary: the tabs of one channel it
//! serves (REQ-6980), the loop that holds each tab's network connections through the engine's web module, the
//! sockets and the proxy, viewer state's challenges asked of the trusted
//! core, and the arguments it starts with. `main.rs` confines the process and calls
//! [`run`].

// No panicking constructs: this crate reads input from outside the
// process. The same list is in each such crate; scripts/check.sh checks
// that they agree.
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

mod agent;
mod arguments;
pub mod broker_rules;
pub mod gateway;
mod live;
mod pictured;
mod process;
mod snapshot;
pub mod sockets;
mod state;
mod tabs;
mod transport;
mod web;

pub use arguments::{Arguments, arguments};
pub use process::run;
pub use snapshot::run as snapshot;
pub use web::fuzzing as web_fuzzing;
pub use web::{Partition as WebPartition, run as web_client};
