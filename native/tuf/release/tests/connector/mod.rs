//! The broker's part for the updater's client run in a test's own process
//! (DEC-7502): the client reaches the network only through its connector
//! channel, which the broker serves a confined updater, and these tests
//! call the client's library in the test's process, which no broker
//! started. The connector is served here instead, by a rule that allows
//! every address: the test host listens on this computer, which the
//! client's own rule allows by `Https::allowing_this_computer`.

use std::net::IpAddr;
use std::sync::Arc;

use confine::broker::connect::{Grant, Judge, Refusal, Verdict};

/// Every name and every address.
struct AnyAddress;

impl Judge for AnyAddress {
    fn name(&self, _host: &str) -> Option<Refusal> {
        None
    }

    fn address(&self, _ip: IpAddr) -> Verdict {
        Verdict { refusal: None, local: false }
    }
}

/// Serves this process's connector, once, before the client first asks
/// for a connection.
pub fn serve() {
    #[cfg(unix)]
    confine::broker::connect::serve_this_process(Grant { judge: Arc::new(AnyAddress), proxy: None, udp_port: None, only: None })
        .expect("the test's connector channel");
}
