//! The web APIs a script is given (work package W2; script-api.md
//! section 9): `fetch`, `Request`, `Response`, `Headers`, `Blob`, `File`,
//! `FormData`, `URL`, `URLSearchParams`, `TextEncoder`, `TextDecoder` and
//! their streams, the Streams standard's classes, `EventSource`,
//! `WebSocket`, `MessageEvent` and `CloseEvent`, each with the names,
//! arguments, results and errors its standard gives but for the numbered
//! departures of section 9.4.
//!
//! The script's side is JavaScript in the prelude (`web/*.js`), written
//! from the standards and citing their sections, with one bundled
//! library, the Streams standard's implementation `web-streams-polyfill`
//! (`web/streams/`, pinned by version and SHA-256; neoteletext-common's
//! DEC-7261). The host's side is [`crate::host::web`]: operations 40 to
//! 49 and events 30 to 41. The network's rules are the web client's and
//! none is here (DEC-7260). [`mock`] stands in for the web client in
//! tests and in the standalone runner.

pub mod mock;

use core::fmt::Write as _;

pub use crate::host::web::{MAX_NETWORK_EVENT_BYTES, NetworkEvent, Web, limits};

/// The Streams standard's implementation, as its package ships it.
const STREAMS: &str = include_str!("web/streams/ponyfill.js");
/// The SHA-256 of each bundled file, as `sha256sum` writes them.
#[cfg(test)]
const STREAMS_SUMS: &str = include_str!("web/streams/SHA256SUMS");
/// The script's side every context has: the Encoding standard's
/// `TextEncoder` and `TextDecoder`, and `URL` and `URLSearchParams`.
const EVERY_CONTEXT: &str = include_str!("web/encoding_url.js");
/// The network's part of the script's side, in the order it is written
/// into the prelude after [`EVERY_CONTEXT`]: each part uses the ones
/// before it. Only a context with `network: true` has it (script-api.md
/// section 9.1; DEC-7863, TODO-7704 step 2).
const NETWORK_PARTS: [&str; 3] = [include_str!("web/streams.js"), include_str!("web/fetch.js"), include_str!("web/sockets.js")];

/// The globals the network's part defines, and so the globals a context
/// without the network lacks (script-api.md section 9.1, DEC-7863). A
/// context started from the snapshot, which holds every part, has them
/// deleted before any of its page's code runs; the crate's test
/// `a_context_without_the_network_has_none_of_its_globals` holds this list
/// to what the two preludes define.
pub const NETWORK_GLOBALS: [&str; 26] = [
    "fetch",
    "Request",
    "Response",
    "Headers",
    "Blob",
    "File",
    "FormData",
    "ReadableStream",
    "ReadableStreamDefaultReader",
    "ReadableStreamBYOBReader",
    "ReadableStreamBYOBRequest",
    "ReadableByteStreamController",
    "ReadableStreamDefaultController",
    "WritableStream",
    "WritableStreamDefaultWriter",
    "WritableStreamDefaultController",
    "TransformStream",
    "TransformStreamDefaultController",
    "ByteLengthQueuingStrategy",
    "CountQueuingStrategy",
    "TextDecoderStream",
    "TextEncoderStream",
    "EventSource",
    "WebSocket",
    "MessageEvent",
    "CloseEvent",
];

/// The script that takes the network's globals off a context started from
/// the snapshot: the host's own, run before any of the page's code.
#[must_use]
pub fn network_withdrawal() -> String {
    let mut script = String::new();
    for name in NETWORK_GLOBALS {
        let _ = write!(script, "delete globalThis.{name};");
    }
    script
}

/// Writes the web APIs' part of the prelude after the shared core's,
/// inside the prelude's one function: the tables the two halves must agree
/// on and the part every context has, then, when `network`, the bundled
/// streams, held in one function of their own that gives its exports and
/// adds no global, and the network's part.
pub(crate) fn write_prelude(out: &mut String, network: bool) {
    for (name, entries) in crate::host::web::prelude_tables() {
        let _ = write!(out, "const {name} = Object.freeze({{");
        for (key, number) in entries {
            let _ = write!(out, "{key}: {number}, ");
        }
        out.push_str("});\n");
    }
    out.push_str(EVERY_CONTEXT);
    out.push('\n');
    if !network {
        // No event of the network reaches a realm without it.
        out.push_str("\nfunction webDispatch() { return 0; }\n");
        return;
    }
    // The package is a universal module: given `exports` and `module` it
    // puts its classes on `exports` and touches nothing else.
    out.push_str("\nconst WebStreams = (function () {\nconst exports = {};\nconst module = { exports };\n");
    out.push_str(STREAMS);
    out.push_str("\nreturn exports;\n}).call(globalThis);\n");
    for part in NETWORK_PARTS {
        out.push_str(part);
        out.push('\n');
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, reason = "tests")]
mod tests {
    use super::*;

    /// DEC-7261: the bundled library is pinned by its SHA-256. The bytes
    /// compiled in are the bytes `web/streams/SHA256SUMS` records, which
    /// `web/streams/fetch.py --check` holds to the package.
    #[test]
    fn the_bundled_streams_are_the_pinned_bytes() {
        let recorded = STREAMS_SUMS.lines().find_map(|line| line.strip_suffix("  ponyfill.js")).unwrap();
        let digest = ring::digest::digest(&ring::digest::SHA256, STREAMS.as_bytes());
        let written = digest.as_ref().iter().fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        });
        assert_eq!(written, recorded);
    }

    /// The prelude with the web APIs in it is one script the container
    /// takes: within the bound on a script's length.
    #[test]
    fn the_whole_prelude_is_a_script_the_container_takes() {
        assert!(crate::ops::prelude().len() <= crate::limits::MAX_SCRIPT_BYTES);
    }
}
