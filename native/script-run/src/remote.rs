//! A channel on the web as the files a run reads (`render
//! https://.../NNN`): its `channel.ttx`, its page files, its scripts, and
//! its sound files and streams, each fetched by the browser's own web
//! client, the program `neoteletext-fetcher` started with `--web-client`
//! and confined as the browser's broker confines it ([`Live`]), so that
//! every rule the browser's network has applies: the broker's judgement of
//! each connection, the local-address rules, TLS. Each request is the one
//! the trusted core makes for a stream file (`core`'s
//! `trusted_core::scripts::sound`): a GET of a file directly in the
//! channel's folder, of the same origin, with no credentials, no cache and
//! no redirect, and a `Range` for the part wanted.
//!
//! A server that answers a range with the whole file (status 200) has its
//! file kept whole, up to [`MAX_REMOTE_FILE_BYTES`], so that it is fetched
//! once.

use std::collections::BTreeMap;

use protocol::script::ContextId;
use protocol::web::{BodySource, CacheMode, Credentials, FromWebClient, Mode, RedirectMode, Referrer, ReferrerPolicy, RequestKind, Start, ToWebClient};

use crate::Failure;
use crate::channel_files::{ChannelFiles, Piece, is_file_name};
use crate::limits::{MAX_REMOTE_FILE_BYTES, REMOTE_ANSWER_WAIT};
use crate::live::Live;
use crate::network::Network as _;

/// HTTP's statuses a file is served with (RFC 9110 sections 15.3.1 and
/// 15.3.7).
const OK: u16 = 200;
/// See [`OK`].
const PARTIAL_CONTENT: u16 = 206;

/// The files of a channel on the web.
pub struct Remote {
    live: Live,
    channel_url: String,
    next_id: u32,
    /// Files a server gave whole, by name; and names it has not.
    whole: BTreeMap<String, Option<Vec<u8>>>,
}

/// A `Content-Range` value's first byte and complete length (RFC 9110
/// section 14.4: `bytes first-last/complete`).
fn content_range(value: &[u8]) -> Option<(u64, u64)> {
    let text = core::str::from_utf8(value).ok()?.trim();
    let (span, complete) = text.strip_prefix("bytes ")?.split_once('/')?;
    let (first, _) = span.split_once('-')?;
    Some((first.trim().parse().ok()?, complete.trim().parse().ok()?))
}

impl Remote {
    /// The channel at `channel_url`, through a web client of its own;
    /// `local` says it is served from this computer (DEC-7466 item 2).
    ///
    /// # Errors
    /// Status 4: the web client cannot be started.
    pub fn start(channel_url: &str, local: bool) -> Result<Self, Failure> {
        Ok(Self { live: Live::start(channel_url, local)?, channel_url: channel_url.to_owned(), next_id: 0, whole: BTreeMap::new() })
    }

    /// One GET of `name`, from byte `from`, `most` bytes of it at most (a
    /// byte at least, so that a range is asked): its status, the first
    /// byte its body starts at, the file's whole length, and the body.
    fn get(&mut self, name: &str, from: u64, most: usize) -> Option<(u16, u64, u64, Vec<u8>)> {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let id = self.next_id;
        let last = from.saturating_add(u64::try_from(most.max(1)).ok()?).saturating_sub(1);
        let start = Start {
            id,
            context: ContextId::Channel,
            kind: RequestKind::Fetch,
            method: String::from("GET"),
            url: format!("{}{name}", self.channel_url),
            client: self.channel_url.clone(),
            headers: vec![(String::from("range"), format!("bytes={from}-{last}").into_bytes())],
            mode: Mode::SameOrigin,
            credentials: Credentials::Omit,
            cache: CacheMode::NoStore,
            redirect: RedirectMode::Error,
            referrer: Referrer::None,
            referrer_policy: ReferrerPolicy::NoReferrer,
            integrity: String::new(),
            keepalive: false,
            body: BodySource::None,
            protocols: Vec::new(),
            last_event_id: String::new(),
            target_space: None,
        };
        self.live.request(0, ToWebClient::Start(Box::new(start)));
        let (mut status, mut first, mut total, mut body) = (0_u16, 0_u64, 0_u64, Vec::new());
        loop {
            match self.live.next_answer(REMOTE_ANSWER_WAIT)? {
                FromWebClient::Head(head) if head.id == id => {
                    status = head.status;
                    let header = |wanted: &str| head.headers.iter().find(|(name, _)| name.eq_ignore_ascii_case(wanted)).map(|(_, value)| value.clone());
                    match status {
                        PARTIAL_CONTENT => (first, total) = header("content-range").as_deref().and_then(content_range)?,
                        OK => total = header("content-length").and_then(|value| core::str::from_utf8(&value).ok()?.trim().parse().ok()).unwrap_or(0),
                        _ => {}
                    }
                    if total > u64::try_from(MAX_REMOTE_FILE_BYTES).unwrap_or(u64::MAX) && status == OK {
                        self.live.request(0, ToWebClient::Abort(id));
                        return None;
                    }
                }
                FromWebClient::Body { id: of, bytes } if of == id => {
                    let length = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
                    body.extend_from_slice(&bytes);
                    if body.len() > MAX_REMOTE_FILE_BYTES {
                        self.live.request(0, ToWebClient::Abort(id));
                        return None;
                    }
                    // The room the body took is given again, as the trusted
                    // core gives it for a stream it reads.
                    if length > 0 {
                        self.live.request(0, ToWebClient::More { id, bytes: length });
                    }
                }
                FromWebClient::End(of) if of == id => break,
                FromWebClient::Failed { id: of, .. } if of == id => return None,
                _ => {}
            }
        }
        if status == OK && total == 0 {
            total = u64::try_from(body.len()).ok()?;
        }
        Some((status, first, total, body))
    }
}

impl ChannelFiles for Remote {
    fn read(&mut self, name: &str, from: u64, most: usize) -> Option<Piece> {
        if !is_file_name(name) {
            return None;
        }
        if let Some(kept) = self.whole.get(name) {
            let bytes = kept.as_ref()?;
            let start = usize::try_from(from).ok()?.min(bytes.len());
            return Some(Piece { bytes: bytes.get(start..start.saturating_add(most).min(bytes.len()))?.to_vec(), total: u64::try_from(bytes.len()).ok()? });
        }
        let Some((status, first, total, body)) = self.get(name, from, most) else {
            self.whole.insert(name.to_owned(), None);
            return None;
        };
        match status {
            PARTIAL_CONTENT if first == from => {
                let mut bytes = body;
                bytes.truncate(most);
                Some(Piece { bytes, total })
            }
            // A range past the file's end is answered with nothing.
            PARTIAL_CONTENT => None,
            OK => {
                self.whole.insert(name.to_owned(), Some(body));
                self.read(name, from, most)
            }
            _ => {
                self.whole.insert(name.to_owned(), None);
                None
            }
        }
    }
}
