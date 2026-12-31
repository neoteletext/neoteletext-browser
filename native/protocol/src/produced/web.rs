//! A script host's requests of its channel's web client, and the web
//! client's answers, as their producers make them (REQ-8058 part 4(b)):
//! the host form both cross the script host's pipe in
//! ([`crate::web::write_request`], [`crate::web::write_answer`]).
//!
//! A request is the script host's, built by the Fetch, `EventSource` and
//! `WebSocket` interfaces from what a script asks, normalized as those
//! standards normalize it. An answer is the web client's, built from what
//! a server sent: its head as hyper reads it (`fetcher/src/web/pool.rs`,
//! `head`), so a status, a reason phrase and a header's value are made as
//! a server may send them and hyper may give them, not as the reader would
//! like them.
//!
//! The messages only the trusted core and the web client exchange
//! (`TabCloses`, `JarKept`, `ForgetJar`, `Confined`, `Jar`, `LocalAccess`)
//! cross another pipe, and are not made here.

use std::collections::BTreeSet;

use super::Source;
use super::script::{any_text, context, from_alphabet, within_u16, within_u32, within_usize};
use crate::web::{
    AddressSpace, BodySource, CacheMode, Credentials, ErrorKind, FromWebClient, Head, Header, MAX_CHUNK_BYTES, MAX_CLOSE_REASON_BYTES, MAX_EVENT_DATA_BYTES,
    MAX_EVENT_ID_BYTES, MAX_EVENT_TYPE_BYTES, MAX_HEADER_BYTES, MAX_HEADER_NAME_BYTES, MAX_HEADER_VALUE_BYTES, MAX_INTEGRITY_BYTES, MAX_METHOD_BYTES,
    MAX_NETWORK_BUFFER_BYTES, MAX_REQUEST_BODY_BYTES, MAX_REQUEST_HEADERS, MAX_RESPONSE_HEADERS, MAX_STATUS_TEXT_BYTES, MAX_SUBPROTOCOL_BYTES, MAX_URL_BYTES,
    MAX_WS_PROTOCOLS, Mode, Reason, RedirectMode, Referrer, ReferrerPolicy, RequestKind, ResponseType, Start, ToWebClient, is_token_byte,
};

// A script host's requests, as this maker numbers them.
const START: usize = 0;
const REQUEST_BODY: usize = 1;
const REQUEST_BODY_END: usize = 2;
const ABORT: usize = 3;
const MORE: usize = 4;
const SOCKET_SEND: usize = 5;
const SOCKET_CLOSE: usize = 6;
const CONTEXT_CLOSES: usize = 7;
/// How many kinds a script host writes its web client.
pub(super) const REQUEST_KINDS: usize = 8;

// The web client's answers to a script host.
const HEAD: usize = 0;
const BODY: usize = 1;
const END: usize = 2;
const FAILED: usize = 3;
const OPENED: usize = 4;
const EVENT: usize = 5;
const RETRYING: usize = 6;
const SOCKET_MESSAGE: usize = 7;
const SOCKET_CLOSED: usize = 8;
const SENT: usize = 9;
/// How many kinds of answer the web client writes a script host.
pub(super) const ANSWER_KINDS: usize = 10;

/// The methods the Fetch standard forbids, which the script host refuses
/// before it writes a request (`crate::web`'s `FORBIDDEN_METHODS`).
const FORBIDDEN_METHODS: [&str; 3] = ["CONNECT", "TRACE", "TRACK"];
/// The Fetch standard's default method, which the script host writes when
/// a script gives none.
const DEFAULT_METHOD: &str = "GET";
/// The schemes of a fetch's and an event stream's address.
const HTTP_SCHEMES: [&str; 2] = ["http://", "https://"];
/// The schemes of a WebSocket's address.
const SOCKET_SCHEMES: [&str; 2] = ["ws://", "wss://"];
/// The status of a switching of protocols (RFC 9110 section 15.2.2): the
/// one informational status hyper gives its caller, which an HTTP/1.1
/// server may send unasked.
const SWITCHING_PROTOCOLS: u16 = 101;
/// The first and last statuses of the informational class (RFC 9110
/// section 15.2), which hyper reads and passes over, but for
/// [`SWITCHING_PROTOCOLS`].
const INFORMATIONAL: core::ops::RangeInclusive<u16> = 100..=199;
/// The first final status (RFC 9110 section 15.3).
const FIRST_FINAL_STATUS: u16 = 200;
/// The greatest status hyper takes: any three digits (the `http` crate's
/// `StatusCode::from_u16`, 100 to 999), which a server may send whatever
/// RFC 9110 section 15 defines.
const HIGHEST_STATUS: u16 = 999;
/// The characters a reason phrase is held to by the web client
/// (`fetcher/src/web/pool.rs`, `head`): visible ASCII, space and tab.
const REASON_PHRASE_CHARACTERS: &[u8] = b" \t!\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~";
/// The characters of an integrity metadata: visible ASCII and space, as a
/// script may write them.
const INTEGRITY_CHARACTERS: &[u8] = b" !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{|}~";
/// A tab, which with the space is a field value's whitespace (RFC 9110
/// section 5.5).
const TAB: u8 = b'\t';
/// The delete character, which the `http` crate's `HeaderValue` refuses.
const DELETE: u8 = 0x7F;
/// The first byte a header's value may have but for the tab (the `http`
/// crate's `HeaderValue`: no control character but the tab).
const FIRST_VALUE_BYTE: u8 = 0x20;

/// The token characters (RFC 9110 section 5.6.2), of which a method, a
/// header's name and a subprotocol are made.
fn token_characters() -> Vec<u8> {
    (0..=u8::MAX).filter(|&byte| is_token_byte(byte)).collect()
}

/// A token of 1 to `most` characters.
fn token(source: &mut Source<'_>, most: usize) -> String {
    from_alphabet(source, &token_characters(), 1, most)
}

/// Makes a script host's request of the kind numbered `kind`.
pub(super) fn make_request(kind: usize, source: &mut Source<'_>) -> Option<ToWebClient> {
    Some(match kind {
        START => ToWebClient::Start(Box::new(start(source))),
        REQUEST_BODY => ToWebClient::RequestBody { id: source.u32(), bytes: piece(source) },
        REQUEST_BODY_END => ToWebClient::RequestBodyEnd(source.u32()),
        ABORT => ToWebClient::Abort(source.u32()),
        MORE => ToWebClient::More { id: source.u32(), bytes: within_u32(source, 1, MAX_NETWORK_BUFFER_BYTES) },
        SOCKET_SEND => {
            let (id, binary, last) = (source.u32(), source.bool(), source.bool());
            ToWebClient::SocketSend { id, binary, last, bytes: socket_piece(source, last) }
        }
        SOCKET_CLOSE => ToWebClient::SocketClose { id: source.u32(), code: source.u16(), reason: any_text(source, MAX_CLOSE_REASON_BYTES) },
        CONTEXT_CLOSES => ToWebClient::ContextCloses(context(source)),
        _ => return None,
    })
}

/// Makes the web client's answer to a script host of the kind numbered
/// `kind`.
pub(super) fn make_answer(kind: usize, source: &mut Source<'_>) -> Option<FromWebClient> {
    Some(match kind {
        HEAD => FromWebClient::Head(Box::new(head(source))),
        BODY => FromWebClient::Body { id: source.u32(), bytes: piece(source) },
        END => FromWebClient::End(source.u32()),
        FAILED => FromWebClient::Failed {
            id: source.u32(),
            error: source.pick(ErrorKind::ALL).unwrap_or(ErrorKind::Network),
            reason: source.pick(Reason::ALL).unwrap_or(Reason::Connection),
        },
        OPENED => {
            let id = source.u32();
            // A WebSocket's has the subprotocol the server chose of those
            // offered, or none; an event stream's has its address.
            if source.bool() {
                let protocol = if source.bool() { token(source, MAX_SUBPROTOCOL_BYTES) } else { String::new() };
                FromWebClient::Opened { id, protocol, url: String::new() }
            } else {
                FromWebClient::Opened { id, protocol: String::new(), url: source.graphic(MAX_URL_BYTES) }
            }
        }
        EVENT => FromWebClient::Event {
            id: source.u32(),
            event: any_text(source, MAX_EVENT_TYPE_BYTES),
            data: any_text(source, MAX_EVENT_DATA_BYTES),
            last_id: any_text(source, MAX_EVENT_ID_BYTES),
        },
        RETRYING => FromWebClient::Retrying(source.u32()),
        SOCKET_MESSAGE => {
            let (id, binary, last) = (source.u32(), source.bool(), source.bool());
            FromWebClient::SocketMessage { id, binary, last, bytes: socket_piece(source, last) }
        }
        SOCKET_CLOSED => FromWebClient::SocketClosed { id: source.u32(), code: source.u16(), reason: any_text(source, MAX_CLOSE_REASON_BYTES), clean: source.bool() },
        SENT => FromWebClient::Sent { id: source.u32(), bytes: u32::try_from(within_usize(source, 1, MAX_REQUEST_BODY_BYTES)).unwrap_or(1) },
        _ => return None,
    })
}

/// The kind number of a script host's request; [`REQUEST_KINDS`] for the
/// trusted core's own messages, which no script host writes.
#[cfg(test)]
pub(super) const fn request_kind(message: &ToWebClient) -> usize {
    match message {
        ToWebClient::Start(_) => START,
        ToWebClient::RequestBody { .. } => REQUEST_BODY,
        ToWebClient::RequestBodyEnd(_) => REQUEST_BODY_END,
        ToWebClient::Abort(_) => ABORT,
        ToWebClient::More { .. } => MORE,
        ToWebClient::SocketSend { .. } => SOCKET_SEND,
        ToWebClient::SocketClose { .. } => SOCKET_CLOSE,
        ToWebClient::ContextCloses(_) => CONTEXT_CLOSES,
        ToWebClient::TabCloses | ToWebClient::JarKept(_) | ToWebClient::ForgetJar => REQUEST_KINDS,
    }
}

/// The kind number of the web client's answer; [`ANSWER_KINDS`] for its
/// messages to the trusted core alone, which no script host is given.
#[cfg(test)]
pub(super) const fn answer_kind(message: &FromWebClient) -> usize {
    match message {
        FromWebClient::Head(_) => HEAD,
        FromWebClient::Body { .. } => BODY,
        FromWebClient::End(_) => END,
        FromWebClient::Failed { .. } => FAILED,
        FromWebClient::Opened { .. } => OPENED,
        FromWebClient::Event { .. } => EVENT,
        FromWebClient::Retrying(_) => RETRYING,
        FromWebClient::SocketMessage { .. } => SOCKET_MESSAGE,
        FromWebClient::SocketClosed { .. } => SOCKET_CLOSED,
        FromWebClient::Sent { .. } => SENT,
        FromWebClient::Confined | FromWebClient::Jar(_) | FromWebClient::LocalAccess(_) => ANSWER_KINDS,
    }
}

/// A piece of a body: 1 to [`MAX_CHUNK_BYTES`] bytes.
fn piece(source: &mut Source<'_>) -> Vec<u8> {
    let length = within_usize(source, 1, MAX_CHUNK_BYTES);
    source.exactly(length)
}

/// A piece of a WebSocket's message: none only as its last.
fn socket_piece(source: &mut Source<'_>, last: bool) -> Vec<u8> {
    let length = within_usize(source, usize::from(!last), MAX_CHUNK_BYTES);
    source.exactly(length)
}

/// Headers as `value` makes their values, as many as fit
/// [`MAX_HEADER_BYTES`] together: the bound both the script host's
/// `Headers` and the web client's reading of a head hold (the latter with
/// `MAX_RESPONSE_HEAD`, which is it).
fn headers(source: &mut Source<'_>, most: usize, name: fn(&mut Source<'_>) -> String, value: fn(&mut Source<'_>) -> Vec<u8>) -> Vec<Header> {
    let mut total = 0_usize;
    let mut headers = Vec::new();
    for _ in 0..source.count(most) {
        let header = (name(source), value(source));
        total = total.saturating_add(header.0.len()).saturating_add(header.1.len());
        if total > MAX_HEADER_BYTES {
            break;
        }
        headers.push(header);
    }
    headers
}

/// A header's name as a script may give it: a token.
fn request_header_name(source: &mut Source<'_>) -> String {
    token(source, MAX_HEADER_NAME_BYTES)
}

/// A header's value as the script host's `Headers` holds it (the Fetch
/// standard, "normalize" and "header value"): no NUL, CR or LF, and no
/// whitespace at either end.
fn request_header_value(source: &mut Source<'_>) -> Vec<u8> {
    let length = source.count(MAX_HEADER_VALUE_BYTES);
    let bytes: Vec<u8> = (0..length).map(|_| source.u8()).filter(|&byte| !matches!(byte, 0 | b'\r' | b'\n')).collect();
    let inner = |byte: &u8| !matches!(*byte, b' ' | TAB);
    let first = bytes.iter().position(inner).unwrap_or(bytes.len());
    let end = bytes.iter().rposition(inner).map_or(first, |last| last.saturating_add(1));
    bytes.get(first..end).unwrap_or_default().to_vec()
}

/// A header's name as hyper gives it: a token, in lower case.
fn response_header_name(source: &mut Source<'_>) -> String {
    token(source, MAX_HEADER_NAME_BYTES).to_ascii_lowercase()
}

/// A header's value as hyper gives it: any byte the `http` crate's
/// `HeaderValue` takes (none of the control characters but the tab, and
/// not the delete character). Over HTTP/2 nothing trims its ends: the
/// `h2` crate passes a field's value as the server sent it.
fn response_header_value(source: &mut Source<'_>) -> Vec<u8> {
    let length = source.count(MAX_HEADER_VALUE_BYTES);
    (0..length).map(|_| source.u8()).filter(|&byte| (byte >= FIRST_VALUE_BYTE && byte != DELETE) || byte == TAB).collect()
}

/// A request's start, as the script host writes one.
fn start(source: &mut Source<'_>) -> Start {
    let kind = source.pick(RequestKind::ALL).unwrap_or(RequestKind::Fetch);
    let socket = kind == RequestKind::WebSocket;
    let mut method = token(source, MAX_METHOD_BYTES);
    if FORBIDDEN_METHODS.iter().any(|forbidden| method.eq_ignore_ascii_case(forbidden)) {
        DEFAULT_METHOD.clone_into(&mut method);
    }
    let schemes = if socket { SOCKET_SCHEMES } else { HTTP_SCHEMES };
    let mut url = source.pick(&schemes).unwrap_or_default().to_owned();
    url.push_str(&source.graphic(MAX_URL_BYTES.saturating_sub(url.len())));
    let mut protocols = if socket { source.list(MAX_WS_PROTOCOLS, |source| token(source, MAX_SUBPROTOCOL_BYTES)) } else { Vec::new() };
    let mut seen = BTreeSet::new();
    protocols.retain(|protocol| seen.insert(protocol.clone()));
    let last_event_id = if kind == RequestKind::EventSource {
        any_text(source, MAX_EVENT_ID_BYTES).chars().filter(|&character| !matches!(character, '\0' | '\r' | '\n')).collect()
    } else {
        String::new()
    };
    Start {
        id: source.u32(),
        context: context(source),
        kind,
        method,
        url,
        client: source.graphic(MAX_URL_BYTES),
        headers: headers(source, MAX_REQUEST_HEADERS, request_header_name, request_header_value),
        mode: source.pick(Mode::ALL).unwrap_or(Mode::Cors),
        credentials: source.pick(Credentials::ALL).unwrap_or(Credentials::SameOrigin),
        cache: source.pick(CacheMode::ALL).unwrap_or(CacheMode::Default),
        redirect: source.pick(RedirectMode::ALL).unwrap_or(RedirectMode::Follow),
        referrer: referrer(source),
        referrer_policy: source.pick(ReferrerPolicy::ALL).unwrap_or(ReferrerPolicy::Unset),
        integrity: from_alphabet(source, INTEGRITY_CHARACTERS, 0, MAX_INTEGRITY_BYTES),
        keepalive: source.bool(),
        body: body(source),
        protocols,
        last_event_id,
        target_space: if source.bool() { source.pick(AddressSpace::ALL) } else { None },
    }
}

/// A request's referrer.
fn referrer(source: &mut Source<'_>) -> Referrer {
    const NONE: usize = 0;
    const CLIENT: usize = 1;
    const REFERRERS: usize = 3;
    match source.below(REFERRERS) {
        NONE => Referrer::None,
        CLIENT => Referrer::Client,
        _ => Referrer::Url(source.graphic(MAX_URL_BYTES)),
    }
}

/// Where a request's body comes from.
fn body(source: &mut Source<'_>) -> BodySource {
    const NONE: usize = 0;
    const BYTES: usize = 1;
    const SOURCES: usize = 3;
    match source.below(SOURCES) {
        NONE => BodySource::None,
        BYTES => BodySource::Bytes(u32::try_from(within_usize(source, 0, MAX_REQUEST_BODY_BYTES)).unwrap_or(0)),
        _ => BodySource::Stream,
    }
}

/// An answer's head, as the web client gives it (`fetcher/src/web/fetch.rs`,
/// `filtered`): an unreadable redirect's empty, any other's status as hyper
/// read it.
fn head(source: &mut Source<'_>) -> Head {
    let response_type = source.pick(ResponseType::ALL).unwrap_or(ResponseType::Basic);
    if response_type == ResponseType::OpaqueRedirect {
        let (id, url) = (source.u32(), source.graphic(MAX_URL_BYTES));
        return Head { id, response_type, status: 0, status_text: String::new(), url, redirected: false, headers: Vec::new() };
    }
    let mut status = within_u16(source, SWITCHING_PROTOCOLS, HIGHEST_STATUS);
    if INFORMATIONAL.contains(&status) && status != SWITCHING_PROTOCOLS {
        status = FIRST_FINAL_STATUS;
    }
    Head {
        id: source.u32(),
        response_type,
        status,
        status_text: from_alphabet(source, REASON_PHRASE_CHARACTERS, 0, MAX_STATUS_TEXT_BYTES),
        url: source.graphic(MAX_URL_BYTES),
        redirected: source.bool(),
        headers: headers(source, MAX_RESPONSE_HEADERS, response_header_name, response_header_value),
    }
}
