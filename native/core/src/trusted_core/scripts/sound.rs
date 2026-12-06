//! The sound files and stream files a channel's decoder asks for its
//! scripts, and the fetcher's answers (the script API's specification
//! version 2, section 12.5 items 4 and 5; DEC-7649, TODO-7650).
//!
//! The trusted core relays by kind and never reads a file's bytes. It
//! holds three things itself:
//! - a sound file's or a stream file's name reaches the fetcher only when
//!   the engine's one rule says the file of that name in the channel's own
//!   folder may be loaded (`sounds::may_load`, P9), as a script's does;
//! - it counts each channel's loads and stream opens a second (section
//!   10.5), a second line behind the decoder, which is the authority: a
//!   request past the rate is answered as failed and never sent;
//! - a file opened from disk has no sound files yet: its requests are
//!   answered as failed.
//!
//! A sound file is fetched by the channel's fetcher, through the engine's
//! agent. A stream file is read with ranged requests that the trusted core
//! itself makes on the channel's web client (the design of DEC-7649,
//! section 5): `GET` of the one address `sounds::sound_url` gives, with a
//! `Range` from the byte the decoder asked, same-origin, no credentials,
//! no store, no redirect. The answer's head is checked here: a 206 must
//! start where asked; a 200 to a ranged request is read from its start,
//! and up to [`MAX_STREAM_DISCARD_BYTES`] before the place are dropped
//! here, never reaching the decoder. The body goes to the decoder in
//! pieces, as the room the decoder grants allows.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use protocol::console::Level;
use protocol::decoder::ToDecoder;
use protocol::decoder::script::ScriptOrder;
use protocol::fetcher::ToFetcher;
use protocol::script::ContextId;
use protocol::script::sound::{
    FetchFailure, MAX_SOUND_LOADS_PER_SECOND, MAX_STREAM_DISCARD_BYTES, MAX_STREAM_FILE_BYTES, MAX_STREAM_REQUESTS_PER_SECOND, SoundAnswer, SoundAsk,
};
use protocol::web::{BodySource, CacheMode, Credentials, FromWebClient, Mode, RedirectMode, Referrer, ReferrerPolicy, RequestKind, Start, ToWebClient};

use super::super::Core;

/// The window the rates are counted over.
const RATE_WINDOW: Duration = Duration::from_secs(1);

/// HTTP's Partial Content and OK (RFC 9110 sections 15.3.7 and 15.3.1).
const PARTIAL_CONTENT: u16 = 206;
/// See [`PARTIAL_CONTENT`].
const OK: u16 = 200;
/// The first request number of the trusted core's own stream requests in a
/// sound tab: any, since the tab is the core's alone.
const FIRST_STREAM_ID: u32 = 1;

/// A stream's request under way on the web client.
#[derive(Clone, Copy, Debug)]
pub(super) struct StreamRequest {
    channel: u32,
    stream: u8,
    request: u16,
    from_byte: u64,
    /// Bytes still to drop before the place asked, of a server that
    /// ignored the range.
    discard: u64,
}

/// The trusted core's stream requests, by the web client's number.
#[derive(Debug, Default)]
pub(super) struct StreamRequests {
    by_id: BTreeMap<u32, StreamRequest>,
    last: u32,
}

/// One channel's sound requests in the current second.
#[derive(Clone, Copy, Debug)]
pub(super) struct Counted {
    since: Instant,
    loads: u32,
    opens: u32,
}

impl Core {
    /// `channel`'s decoder asks for a sound file or a stream file of its
    /// scripts, or feeds or closes a stream's request.
    pub(super) fn script_sound(&mut self, channel: u32, ask: SoundAsk) {
        let name = match ask {
            SoundAsk::Wanted { name, .. } | SoundAsk::StreamOpen { name, .. } => Some(name),
            SoundAsk::StreamMore { .. } | SoundAsk::StreamClose { .. } => None,
        };
        if let Some(name) = name {
            let refusal = if !self.sound_in_rate(channel, &ask) {
                Some("the channel asked for sound files or streams faster than its rate")
            } else if !self.sound_in_folder(channel, name) {
                Some("a script named a sound file that is not in its channel's own folder, or its channel is a file opened from disk")
            } else {
                None
            };
            if let Some(why) = refusal {
                self.log(Level::Warning, Some(channel), &format!("the sound file {} was not fetched: {why}", name.as_str()));
                let answer = match ask {
                    SoundAsk::Wanted { load, .. } => SoundAnswer::Failed { load, reason: FetchFailure::Refused },
                    SoundAsk::StreamOpen { stream, request, .. } | SoundAsk::StreamMore { stream, request, .. } | SoundAsk::StreamClose { stream, request } => {
                        SoundAnswer::StreamFailed { stream, request, reason: FetchFailure::Refused }
                    }
                };
                return self.tell(channel, ToDecoder::Script(ScriptOrder::Sound(answer)));
            }
        }
        match ask {
            SoundAsk::Wanted { .. } => self.tell_fetcher(channel, &ToFetcher::Sound(ask)),
            SoundAsk::StreamOpen { stream, request, name, from_byte } => self.stream_open(channel, stream, request, name, from_byte),
            SoundAsk::StreamMore { stream, request, bytes } => {
                if let Some(id) = self.stream_id(channel, stream, request) {
                    let _ = self.sound_request(channel, &ToWebClient::More { id, bytes });
                }
            }
            SoundAsk::StreamClose { stream, request } => {
                if let Some(id) = self.stream_id(channel, stream, request) {
                    self.scripts.streams.by_id.remove(&id);
                    let _ = self.sound_request(channel, &ToWebClient::Abort(id));
                }
            }
        }
    }

    fn stream_id(&self, channel: u32, stream: u8, request: u16) -> Option<u32> {
        self.scripts.streams.by_id.iter().find(|(_, held)| held.channel == channel && held.stream == stream && held.request == request).map(|(id, _)| *id)
    }

    /// Opens a ranged request of a stream file on the channel's web client.
    fn stream_open(&mut self, channel: u32, stream: u8, request: u16, name: neoteletext_core::types::SoundName, from_byte: u64) {
        let failed = |reason| ToDecoder::Script(ScriptOrder::Sound(SoundAnswer::StreamFailed { stream, request, reason }));
        let Some(web) = self.session.all_tabs().find(|tab| tab.channel.id == channel).and_then(|tab| tab.channel.web.clone()) else {
            return self.tell(channel, failed(FetchFailure::Refused));
        };
        let Some(url) = neoteletext_web::url::Url::parse(&web).ok().and_then(|folder| neoteletext_web::sounds::sound_url(&folder, name).ok()) else {
            return self.tell(channel, failed(FetchFailure::Refused));
        };
        let streams = &mut self.scripts.streams;
        streams.last = streams.last.wrapping_add(1).max(FIRST_STREAM_ID);
        let id = streams.last;
        streams.by_id.insert(id, StreamRequest { channel, stream, request, from_byte, discard: 0 });
        let start = Start {
            id,
            context: ContextId::Channel,
            kind: RequestKind::Fetch,
            method: String::from("GET"),
            url: url.as_str().to_owned(),
            client: web,
            headers: vec![(String::from("range"), format!("bytes={from_byte}-").into_bytes())],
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
        if let Err(why) = self.sound_request(channel, &ToWebClient::Start(Box::new(start))) {
            self.scripts.streams.by_id.remove(&id);
            self.log(Level::Warning, Some(channel), &format!("the stream {} was not fetched: {why}", name.as_str()));
            self.tell(channel, failed(FetchFailure::Network));
        }
    }

    /// The web client answered one of the trusted core's stream requests
    /// of `channel`'s scripts.
    pub(super) fn stream_answered(&mut self, channel: u32, answer: FromWebClient) {
        let id = match &answer {
            FromWebClient::Head(head) => head.id,
            FromWebClient::Body { id, .. } | FromWebClient::Failed { id, .. } | FromWebClient::End(id) => *id,
            _ => return,
        };
        let Some(asked) = self.scripts.streams.by_id.get(&id).copied().filter(|asked| asked.channel == channel) else { return };
        let (stream, request) = (asked.stream, asked.request);
        let order = |answer| ToDecoder::Script(ScriptOrder::Sound(answer));
        match answer {
            FromWebClient::Head(head) => {
                let range = head.headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("content-range")).map(|(_, value)| value.as_slice());
                let verdict = match head.status {
                    PARTIAL_CONTENT => content_range(range.unwrap_or_default()).filter(|(start, _)| *start == asked.from_byte).map(|(_, total)| (0, total)),
                    OK if asked.from_byte <= MAX_STREAM_DISCARD_BYTES => Some((asked.from_byte, None)),
                    _ => None,
                };
                let Some((discard, total)) = verdict else {
                    let reason = if head.status == PARTIAL_CONTENT || head.status == OK { FetchFailure::Range } else { FetchFailure::Status };
                    self.scripts.streams.by_id.remove(&id);
                    let _ = self.sound_request(channel, &ToWebClient::Abort(id));
                    return self.tell(channel, order(SoundAnswer::StreamFailed { stream, request, reason }));
                };
                if let Some(entry) = self.scripts.streams.by_id.get_mut(&id) {
                    entry.discard = discard;
                }
                let total_bytes = total.filter(|total| *total <= MAX_STREAM_FILE_BYTES);
                self.tell(channel, order(SoundAnswer::StreamHead { stream, request, start_byte: asked.from_byte, total_bytes }));
            }
            FromWebClient::Body { bytes, .. } => {
                let dropped = usize::try_from(asked.discard).unwrap_or(usize::MAX).min(bytes.len());
                if dropped > 0 {
                    if let Some(entry) = self.scripts.streams.by_id.get_mut(&id) {
                        entry.discard = entry.discard.saturating_sub(u64::try_from(dropped).unwrap_or(u64::MAX));
                    }
                    // Room the decoder never saw used is given back here.
                    let _ = self.sound_request(channel, &ToWebClient::More { id, bytes: u32::try_from(dropped).unwrap_or(u32::MAX) });
                }
                let rest = bytes.get(dropped..).unwrap_or_default();
                if !rest.is_empty() {
                    self.tell(channel, order(SoundAnswer::StreamPiece { stream, request, bytes: rest.to_vec() }));
                }
            }
            FromWebClient::End(_) => {
                self.scripts.streams.by_id.remove(&id);
                self.tell(channel, order(SoundAnswer::StreamEnd { stream, request }));
            }
            FromWebClient::Failed { .. } => {
                self.scripts.streams.by_id.remove(&id);
                self.tell(channel, order(SoundAnswer::StreamFailed { stream, request, reason: FetchFailure::Network }));
            }
            _ => {}
        }
    }

    /// The web client that fetched `channel`'s streams ended: each request
    /// under way failed.
    pub(super) fn streams_failed(&mut self, channel: u32) {
        let ended: Vec<(u32, StreamRequest)> =
            self.scripts.streams.by_id.iter().filter(|(_, held)| held.channel == channel).map(|(id, held)| (*id, *held)).collect();
        for (id, held) in ended {
            self.scripts.streams.by_id.remove(&id);
            let answer = SoundAnswer::StreamFailed { stream: held.stream, request: held.request, reason: FetchFailure::Network };
            self.tell(channel, ToDecoder::Script(ScriptOrder::Sound(answer)));
        }
    }

    /// What `channel`'s fetcher answered: passed to its decoder unread.
    pub(super) fn script_sound_answered(&mut self, channel: u32, answer: SoundAnswer) {
        self.tell(channel, ToDecoder::Script(ScriptOrder::Sound(answer)));
    }

    /// Counts a load or a stream open of `channel` against its second's
    /// rate; feeding and closing are not counted.
    fn sound_in_rate(&mut self, channel: u32, ask: &SoundAsk) -> bool {
        let now = Instant::now();
        let counted = self.scripts.sound_rates.entry(channel).or_insert(Counted { since: now, loads: 0, opens: 0 });
        if now.saturating_duration_since(counted.since) >= RATE_WINDOW {
            *counted = Counted { since: now, loads: 0, opens: 0 };
        }
        let (count, most) = match ask {
            SoundAsk::Wanted { .. } => (&mut counted.loads, MAX_SOUND_LOADS_PER_SECOND),
            // A stream's first request may be followed at once by a ranged
            // one at the place asked for: the two are the one open
            // (section 12.8), so each open may take two requests.
            SoundAsk::StreamOpen { .. } => (&mut counted.opens, MAX_STREAM_REQUESTS_PER_SECOND.saturating_mul(2)),
            SoundAsk::StreamMore { .. } | SoundAsk::StreamClose { .. } => return true,
        };
        *count = count.saturating_add(1);
        *count <= most
    }

    /// Whether `name` is a file the channel's own folder may give
    /// (`sounds::may_load`, P9): never for a channel with no folder on the
    /// web.
    fn sound_in_folder(&self, channel: u32, name: neoteletext_core::types::SoundName) -> bool {
        let Some(web) = self.session.all_tabs().find(|tab| tab.channel.id == channel).and_then(|tab| tab.channel.web.clone()) else { return false };
        neoteletext_web::url::Url::parse(&web).is_ok_and(|folder| {
            neoteletext_web::sounds::sound_url(&folder, name).is_ok_and(|address| neoteletext_web::sounds::may_load(&folder, name, &address))
        })
    }
}

/// A `Content-Range` value's first byte and complete length (RFC 9110
/// section 14.4: `bytes first-last/complete`, the complete length `*`
/// when unknown).
fn content_range(value: &[u8]) -> Option<(u64, Option<u64>)> {
    let text = core::str::from_utf8(value).ok()?.trim();
    let range = text.strip_prefix("bytes ")?;
    let (span, complete) = range.split_once('/')?;
    let (first, _) = span.split_once('-')?;
    let first = first.trim().parse().ok()?;
    let complete = if complete.trim() == "*" { None } else { Some(complete.trim().parse().ok()?) };
    Some((first, complete))
}
