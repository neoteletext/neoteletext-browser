//! The web client process's loop: the trusted core's messages in, each
//! request a task of its own on the one thread, and the events out, each
//! with its tab before it as on a channel fetcher's pipe (REQ-6980). A
//! process serves one partition (the browser's DEC-7268): a start with
//! another partition's token ends it, as a message that is no message
//! does. The messages are `protocol::web`'s, the one definition the
//! script host, the trusted core and this process share (DEC-7317).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{BufReader, BufWriter, Read, Write};
use std::rc::Rc;
use std::time::{Duration, Instant};

use hyper::body::Bytes;
use neoteletext_web::proxy::Proxy;
use protocol::fetcher::PROCESS_TAB;
use protocol::local_access::{LocalAccess, LocalKind};
use protocol::script::ContextId;
use protocol::web::{
    AddressSpace, BodySource, CacheMode, ErrorKind, FETCH_WINDOW_BYTES, FromWebClient, Head, JarPiece, MAX_CHUNK_BYTES, MAX_JAR_BYTES,
    MAX_NETWORK_BUFFER_BYTES, MAX_REQUEST_BODY_BYTES, Mode, PartitionToken, Reason, RedirectMode, RequestKind, Start, ToWebClient, is_header_value,
    read_to_client, write_from_client,
};
use tokio::sync::{Notify, Semaphore, mpsc};
use tokio::task::JoinHandle;

use super::connect::Settings;
use super::cookies::{Jar, Suffixes, bundled_suffixes};
use super::cors::PreflightCache;
use super::fetch::{Engine, Fetched, fetch};
use super::limits::{
    BODY_IDLE_TIMEOUT, DEFAULT_RETRY, KEEPALIVE_DEADLINE, MAX_BODY_BYTES_PER_TAB, MAX_HELD_BODY_BYTES, MAX_KEEPALIVE_BODY_BYTES, MAX_REQUESTS_PER_TAB,
    MAX_RETRY, MAX_UPLOADS_PER_TAB, MAX_WAITING_PER_TAB, MIN_RETRY, QUEUED_MESSAGES, START_BURST, STARTS_PER_SECOND,
};
use super::policy::ChannelPolicy;
use super::pool::Pool;
use super::rate::{Bucket, PartitionRates, SECOND};
use super::socket::{self, Command, Told};
use super::sse::EventStream;

/// What the reader thread found on the pipe.
enum FromCore {
    /// A message, and the tab it is for.
    Message(u32, ToWebClient),
    /// The pipe ended.
    End,
    /// The pipe broke, or carried what is no message.
    Broken(String),
}

/// The room a request's answer has: the bytes the trusted core will take.
struct Room {
    bytes: Cell<u32>,
    more: Notify,
    /// Whether the request outlived its page (a keepalive request whose
    /// context or tab closed): its answer is then told to no one, and
    /// waits for no room.
    detached: Cell<bool>,
}

impl Room {
    /// Waits for room for `count` bytes, and takes it.
    async fn take(&self, count: usize) {
        let count = u32::try_from(count).unwrap_or(u32::MAX).clamp(1, FETCH_WINDOW_BYTES);
        loop {
            let notified = self.more.notified();
            if self.detached.get() {
                return;
            }
            if let Some(left) = self.bytes.get().checked_sub(count) {
                self.bytes.set(left);
                return;
            }
            notified.await;
        }
    }

    /// A new request's room.
    fn new() -> Rc<Self> {
        Rc::new(Self { bytes: Cell::new(FETCH_WINDOW_BYTES), more: Notify::new(), detached: Cell::new(false) })
    }

    /// Lets the request go on with no one to tell.
    fn detach(&self) {
        self.detached.set(true);
        self.more.notify_waiters();
    }

    fn add(&self, count: u32) {
        self.bytes.set(self.bytes.get().saturating_add(count).min(MAX_NETWORK_BUFFER_BYTES));
        self.more.notify_waiters();
    }
}

/// A tab's requests: those under way counted, those waiting counted, and
/// its starts held to a rate.
struct Tab {
    under_way: Semaphore,
    waiting: Cell<usize>,
    /// Its request bodies still arriving, at most [`MAX_UPLOADS_PER_TAB`].
    uploads: Cell<usize>,
    /// The bytes of its request bodies held, at most
    /// [`MAX_BODY_BYTES_PER_TAB`].
    body_bytes: Cell<usize>,
    /// The starts it may still make.
    starts: Bucket,
}

/// A request counted as waiting until it is dropped.
struct Waiting<'a>(&'a Tab);

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.0.waiting.set(self.0.waiting.get().saturating_sub(1));
    }
}

impl Tab {
    fn new() -> Self {
        Self {
            under_way: Semaphore::new(MAX_REQUESTS_PER_TAB),
            waiting: Cell::new(0),
            uploads: Cell::new(0),
            body_bytes: Cell::new(0),
            starts: Bucket::new(u64::from(START_BURST), u64::from(STARTS_PER_SECOND), SECOND, Instant::now()),
        }
    }

    /// Whether the tab may start a request now: [`STARTS_PER_SECOND`] a
    /// second after a burst of [`START_BURST`].
    fn admits(&self, now: Instant) -> bool {
        self.starts.try_take(1, now)
    }

    /// Waits for one of the tab's [`MAX_REQUESTS_PER_TAB`] places.
    async fn enter(&self) -> Result<tokio::sync::SemaphorePermit<'_>, Reason> {
        if self.waiting.get() >= MAX_WAITING_PER_TAB {
            return Err(Reason::Busy);
        }
        self.waiting.set(self.waiting.get().saturating_add(1));
        let _waiting = Waiting(self);
        self.under_way.acquire().await.map_err(|_| Reason::Busy)
    }
}

/// The bytes of one request's body held, counted against its tab and the
/// process (security review of 3 December 2026, P08-1), and given back
/// when it is dropped, however the request ends: refused, aborted, closed
/// with its context or tab, or ended.
struct BodyBytes {
    tab: Rc<Tab>,
    process: Rc<Cell<usize>>,
    bytes: usize,
}

impl BodyBytes {
    /// Counts `more` bytes, unless the tab or the process would then hold
    /// more than its bound; then nothing is counted and it says no.
    fn add(&mut self, more: usize) -> bool {
        let tab = self.tab.body_bytes.get().saturating_add(more);
        let process = self.process.get().saturating_add(more);
        if tab > MAX_BODY_BYTES_PER_TAB || process > MAX_HELD_BODY_BYTES {
            return false;
        }
        self.tab.body_bytes.set(tab);
        self.process.set(process);
        self.bytes = self.bytes.saturating_add(more);
        true
    }
}

impl Drop for BodyBytes {
    fn drop(&mut self) {
        self.tab.body_bytes.set(self.tab.body_bytes.get().saturating_sub(self.bytes));
        self.process.set(self.process.get().saturating_sub(self.bytes));
    }
}

/// A request body arriving, counted among its tab's [`Tab::uploads`]
/// until it is whole or the request ends.
struct Arriving(Rc<Tab>);

impl Drop for Arriving {
    fn drop(&mut self) {
        self.0.uploads.set(self.0.uploads.get().saturating_sub(1));
    }
}

/// A request whose body is arriving: its start, the body so far, and
/// what it counts against its tab and the process.
struct Upload {
    start: Box<Start>,
    body: Vec<u8>,
    held: BodyBytes,
    _arriving: Arriving,
}

impl Upload {
    /// The upload of `start`, counted among `tab`'s, with the process's
    /// count of bytes held `process`.
    fn new(start: Box<Start>, tab: &Rc<Tab>, process: &Rc<Cell<usize>>) -> Self {
        tab.uploads.set(tab.uploads.get().saturating_add(1));
        Self { start, body: Vec::new(), held: BodyBytes { tab: Rc::clone(tab), process: Rc::clone(process), bytes: 0 }, _arriving: Arriving(Rc::clone(tab)) }
    }
}

/// A socket's task's end of its commands, and the count of bytes handed
/// over to it.
type Socket = (mpsc::UnboundedReceiver<Command>, Rc<Cell<usize>>);

/// A request, known by its tab and the number its script host gave it.
type Key = (u32, u32);

/// A request that has started and not ended.
struct Live {
    /// The context that started it, with which it ends.
    context: ContextId,
    room: Rc<Room>,
    /// Its task, once its body is whole.
    task: Option<JoinHandle<()>>,
    /// Its start and the body so far, while the body is arriving.
    upload: Option<Upload>,
    /// Whether it is a keepalive request, which outlives its context.
    keepalive: bool,
    /// A socket's way in for what the script sends, and the bytes handed
    /// over that the socket has not yet taken.
    socket: Option<(mpsc::UnboundedSender<Command>, Rc<Cell<usize>>)>,
}

/// A request's task, telling its events and waiting for its room.
struct Teller<'a> {
    shared: &'a Shared,
    room: &'a Room,
    tab: u32,
}

impl Told for Teller<'_> {
    async fn tell(&self, event: FromWebClient) {
        self.shared.tell(self.room, self.tab, event).await;
    }

    async fn room(&self, count: usize) {
        self.room.take(count).await;
    }

    async fn jar(&self) {
        self.shared.send_jar().await;
    }

    async fn sending(&self, count: usize) {
        self.shared.engine.rates.bytes_sent.take(u64::try_from(count).unwrap_or(u64::MAX)).await;
    }
}

/// What the loop and every request's task share.
struct Shared {
    engine: Engine,
    live: RefCell<HashMap<Key, Live>>,
    tabs: RefCell<HashMap<u32, Rc<Tab>>>,
    events: mpsc::Sender<(u32, FromWebClient)>,
    /// The bytes of the bodies of the keepalive requests under way.
    keepalive_bytes: Cell<usize>,
    /// The bytes of every request body held, arriving or under way, at
    /// most [`MAX_HELD_BODY_BYTES`] (P08-1).
    body_bytes: Rc<Cell<usize>>,
}

/// A keepalive request's share of the quota, given back when its task
/// ends, however it ends.
struct Quota(Rc<Shared>, usize);

impl Drop for Quota {
    fn drop(&mut self) {
        self.0.keepalive_bytes.set(self.0.keepalive_bytes.get().saturating_sub(self.1));
    }
}

impl Shared {
    /// Sends an event of the tab `tab` to the trusted core, waiting while
    /// the pipe is full. After the pipe has gone there is no one to tell.
    async fn send(&self, tab: u32, event: FromWebClient) {
        let _ = self.events.send((tab, event)).await;
    }

    /// Writes the jar out for the trusted core to keep, if it changed.
    async fn send_jar(&self) {
        if !self.engine.jar.borrow_mut().take_changed() {
            return;
        }
        for session in [false, true] {
            let written = self.engine.jar.borrow().write(session);
            let mut pieces = written.chunks(MAX_CHUNK_BYTES).peekable();
            if pieces.peek().is_none() {
                self.send(PROCESS_TAB, FromWebClient::Jar(JarPiece { session, last: true, bytes: Vec::new() })).await;
            }
            while let Some(piece) = pieces.next() {
                self.send(PROCESS_TAB, FromWebClient::Jar(JarPiece { session, last: pieces.peek().is_none(), bytes: piece.to_vec() })).await;
            }
        }
    }

    /// The request `key` has ended: it is no longer live. Its tab is kept,
    /// with what it has left of its rate, until the tab closes.
    fn ended(&self, key: Key) {
        self.live.borrow_mut().remove(&key);
    }

    /// Ends, unanswered, every request `which` picks. A keepalive request
    /// under way is not ended (the Fetch standard's keepalive flag, the
    /// script API's departure D9): it goes on for at most
    /// [`KEEPALIVE_DEADLINE`], and its answer is told to no one.
    fn end_all(&self, which: impl Fn(Key, &Live) -> bool) {
        self.live.borrow_mut().retain(|&key, live| {
            if !which(key, live) {
                return true;
            }
            match live.task.take() {
                Some(task) if live.keepalive => {
                    live.room.detach();
                    tokio::task::spawn_local(async move {
                        tokio::time::sleep(KEEPALIVE_DEADLINE).await;
                        task.abort();
                    });
                }
                Some(task) => task.abort(),
                None => {}
            }
            false
        });
    }

    /// Tells the trusted core an event of a request, unless the request
    /// outlived its page.
    async fn tell(&self, room: &Room, tab: u32, event: FromWebClient) {
        if !room.detached.get() {
            self.send(tab, event).await;
        }
    }
}

/// Whether trying an event stream again cannot help: the failure was a
/// rule's, not the network's (the HTML standard, section 9.2.3: a network
/// error is retried "unless the user agent knows that to be futile").
fn is_futile(reason: Reason) -> bool {
    // A refusal of this computer or the local network, and a name refused
    // before lookup, go as a connection that failed does: the stream is
    // tried again, so that a script cannot tell them from a name that does
    // not exist (REQ-7481), and the cause is in the logs alone.
    !matches!(
        reason,
        Reason::Connection
            | Reason::Timeout
            | Reason::Protocol
            | Reason::Proxy
            | Reason::Coding
            | Reason::LocalOff
            | Reason::LocalNotListed
            | Reason::LocalName
            | Reason::LocalPermission
            | Reason::DevicePermission
            | Reason::LocalRefused
            // The partition opened connections too fast: a later try may
            // find room (TODO-7273).
            | Reason::ConnectionRate
    )
}

/// A script's `fetch`: what was written of its body, the answer's head,
/// then its body as far as there is room for it.
async fn fetch_one(shared: &Shared, (tab, id): Key, start: &Start, body: Option<Bytes>, room: &Room) -> Result<(), Reason> {
    let fetched = fetch(&shared.engine, start, body).await;
    shared.send_jar().await;
    let Fetched { response_type, status, status_text, url, redirected, headers, body, sent } = fetched?;
    if let Some(bytes) = u32::try_from(sent).ok().filter(|&bytes| bytes > 0) {
        shared.tell(room, tab, FromWebClient::Sent { id, bytes }).await;
    }
    shared.tell(room, tab, FromWebClient::Head(Box::new(Head { id, response_type, status, status_text, url, redirected, headers }))).await;
    let Some(mut reader) = body else { return Ok(()) };
    // The time the trusted core takes to make room is not the server's.
    while let Some(bytes) = tokio::time::timeout(BODY_IDLE_TIMEOUT, reader.piece()).await.map_err(|_| Reason::Timeout)?? {
        room.take(bytes.len()).await;
        shared.tell(room, tab, FromWebClient::Body { id, bytes }).await;
    }
    Ok(())
}

/// Whether an answer's `Content-Type` is `text/event-stream`, whatever its
/// parameters.
fn is_event_stream(fetched: &Fetched) -> bool {
    fetched
        .headers
        .iter()
        .find(|(name, _)| name == "content-type")
        .is_some_and(|(_, value)| value.split(|&byte| byte == b';').next().unwrap_or_default().trim_ascii().eq_ignore_ascii_case(b"text/event-stream"))
}

/// A script's `EventSource` (the HTML standard, section 9.2): the stream
/// opened, its events sent on, and after a failure of the network opened
/// again with the last event's ID. It ends only by failing for good; the
/// script closes it by aborting.
async fn event_source(shared: &Shared, (tab, id): Key, start: &Start, room: &Room) -> Result<(), Reason> {
    let mut stream = EventStream::after(&start.last_event_id);
    let mut request = start.clone();
    // The standard's request: a `GET` that is never cached, read across
    // origins only by CORS. Seen from `fetch` it is a fetch.
    "GET".clone_into(&mut request.method);
    (request.kind, request.mode, request.cache, request.redirect, request.body) =
        (RequestKind::Fetch, Mode::Cors, CacheMode::NoStore, RedirectMode::Follow, BodySource::None);
    request.integrity = String::new();
    request.last_event_id = String::new();
    request.headers = vec![("accept".to_owned(), b"text/event-stream".to_vec())];
    loop {
        request.headers.retain(|(name, _)| name != "last-event-id");
        if !stream.last_id().is_empty() && is_header_value(stream.last_id().as_bytes()) {
            request.headers.push(("last-event-id".to_owned(), stream.last_id().as_bytes().to_vec()));
        }
        let fetched = fetch(&shared.engine, &request, None).await;
        shared.send_jar().await;
        match fetched {
            Ok(fetched) => {
                let streams = fetched.status == 200 && is_event_stream(&fetched);
                let Some(mut reader) = fetched.body.filter(|_| streams) else { return Err(Reason::NotEventStream) };
                // The address that answered, after redirects: its origin is
                // each event's (the HTML standard, section 9.2.6).
                shared.send(tab, FromWebClient::Opened { id, protocol: String::new(), url: fetched.url }).await;
                // Until the connection ends, however it ends.
                while let Ok(Some(bytes)) = reader.piece().await {
                    let mut events = Vec::new();
                    stream.push(&bytes, &mut |event| events.push(event)).map_err(|_| Reason::TooLarge)?;
                    for event in events {
                        room.take(event.data.len().saturating_add(event.kind.len()).saturating_add(event.last_id.len())).await;
                        shared.send(tab, FromWebClient::Event { id, event: event.kind, data: event.data, last_id: event.last_id }).await;
                    }
                }
            }
            Err(reason) if is_futile(reason) => return Err(reason),
            Err(_) => {}
        }
        stream.connection_ended();
        shared.send(tab, FromWebClient::Retrying(id)).await;
        let wait = stream.retry().map_or(DEFAULT_RETRY, Duration::from_millis).clamp(MIN_RETRY, MAX_RETRY);
        tokio::time::sleep(wait).await;
    }
}

/// The failure a script is told of for `reason`: a time limit's is the
/// standard's `TimeoutError`, any other a network error.
const fn failure(id: u32, reason: Reason) -> FromWebClient {
    let error = if matches!(reason, Reason::Timeout) { ErrorKind::Timeout } else { ErrorKind::Network };
    FromWebClient::Failed { id, error, reason }
}

/// One request, from its place among its tab's to its last event. Its
/// body's bytes stay counted against its tab and the process until it
/// ends.
async fn serve(shared: Rc<Shared>, tab: Rc<Tab>, key: Key, start: Box<Start>, body: Option<(Bytes, BodyBytes)>, room: Rc<Room>, socket: Option<Socket>) {
    let (body, _held) = body.map_or((None, None), |(bytes, held)| (Some(bytes), Some(held)));
    let outcome = async {
        // The keepalive requests under way together have a bound on their
        // bodies, which the script host held first and may not have.
        let _quota = if start.keepalive && start.kind == RequestKind::Fetch {
            let bytes = body.as_ref().map_or(0, Bytes::len);
            let under_way = shared.keepalive_bytes.get().saturating_add(bytes);
            if under_way > MAX_KEEPALIVE_BODY_BYTES {
                return Err(Reason::TooLarge);
            }
            shared.keepalive_bytes.set(under_way);
            Some(Quota(Rc::clone(&shared), bytes))
        } else {
            None
        };
        let _place = tab.enter().await?;
        match (start.kind, socket) {
            (RequestKind::EventSource, _) => event_source(&shared, key, &start, &room).await.map(|()| FromWebClient::End(key.1)),
            (RequestKind::Fetch, _) => fetch_one(&shared, key, &start, body, &room).await.map(|()| FromWebClient::End(key.1)),
            // A socket's last event is its closing, which it returns.
            (RequestKind::WebSocket, Some((mut commands, queued))) => {
                let told = Teller { shared: &shared, room: &room, tab: key.0 };
                socket::run(&shared.engine, &start, &told, &mut commands, &queued).await
            }
            (RequestKind::WebSocket, None) => Err(Reason::Request),
        }
    }
    .await;
    // A request that outlived its page ends in silence, and its number
    // may by now be another request's.
    if room.detached.get() {
        return;
    }
    // No longer live before its last event is said, so an abort that
    // crosses it is answered by nothing more.
    shared.ended(key);
    shared.send(key.0, outcome.unwrap_or_else(|reason| failure(key.1, reason))).await;
}

/// The tab `tab`'s count and rate.
fn tab_of(shared: &Shared, tab: u32) -> Rc<Tab> {
    Rc::clone(shared.tabs.borrow_mut().entry(tab).or_insert_with(|| Rc::new(Tab::new())))
}

/// Starts the task of a request whose body, if it has one, is whole, with
/// the bytes it holds counted.
fn spawn(shared: &Rc<Shared>, key: Key, start: Box<Start>, body: Option<(Vec<u8>, BodyBytes)>) {
    let tab = tab_of(shared, key.0);
    let mut live = shared.live.borrow_mut();
    let Some(entry) = live.get_mut(&key) else { return };
    // A socket's commands reach its task by a queue of its own.
    let socket = (start.kind == RequestKind::WebSocket).then(|| {
        let (commands, taken) = mpsc::unbounded_channel();
        let queued = Rc::new(Cell::new(0));
        entry.socket = Some((commands, Rc::clone(&queued)));
        (taken, queued)
    });
    // The request's tab and kind go with its task, for the log of local
    // access (DEC-7466 item 4).
    let kind = match start.kind {
        RequestKind::Fetch => LocalKind::Fetch,
        RequestKind::EventSource => LocalKind::EventStream,
        RequestKind::WebSocket => LocalKind::WebSocket,
    };
    let served = serve(Rc::clone(shared), tab, key, start, body.map(|(bytes, held)| (Bytes::from(bytes), held)), Rc::clone(&entry.room), socket);
    entry.task = Some(tokio::task::spawn_local(super::connect::ASKING.scope((key.0, kind), served)));
}

/// Fails a request that never became a task, or was stopped as one.
async fn refuse(shared: &Shared, key: Key, event: FromWebClient) {
    shared.ended(key);
    shared.send(key.0, event).await;
}

/// The bytes a request's body may still take: its stated length for
/// bytes, the bound for a stream.
fn stated(body: BodySource) -> usize {
    match body {
        BodySource::None => 0,
        BodySource::Bytes(length) => usize::try_from(length).unwrap_or(usize::MAX).min(MAX_REQUEST_BODY_BYTES),
        BodySource::Stream => MAX_REQUEST_BODY_BYTES,
    }
}

/// Starts the request `start` of the tab `tab`, or refuses it: its tab
/// or its partition past its rate, or a body more than the tab may have
/// arriving.
async fn start_request(shared: &Rc<Shared>, tab: u32, start: Box<Start>) {
    let key = (tab, start.id);
    // A number is its script host's choice, so one in use twice is
    // that host's fault alone and costs no one else: the second
    // start is not served, and the first goes on.
    if shared.live.borrow().contains_key(&key) {
        return;
    }
    // The tab's rate, then the whole partition's, every tab of the
    // channel together (TODO-7273, DEC-7282 item 8): counted when
    // a request starts and never given back (DEC-7369 item 8). A
    // body arriving is counted against its tab before any of it is
    // held (P08-1): a tab with as many as its script host may have
    // under way is busy.
    let now = Instant::now();
    let rates = &shared.engine.rates;
    let counts = tab_of(shared, tab);
    let refused = if !counts.admits(now) || (start.body != BodySource::None && counts.uploads.get() >= MAX_UPLOADS_PER_TAB) {
        Some(Reason::Busy)
    } else if start.kind != RequestKind::Fetch && !rates.stream_opens.try_take(1, now) {
        Some(Reason::StreamRate)
    } else if !rates.starts.try_take(1, now) {
        Some(Reason::PartitionRate)
    } else {
        None
    };
    let room = Room::new();
    shared.live.borrow_mut().insert(
        key,
        Live { context: start.context, room, task: None, upload: None, keepalive: start.keepalive && start.kind == RequestKind::Fetch, socket: None },
    );
    if let Some(reason) = refused {
        refuse(shared, key, failure(start.id, reason)).await;
    } else if start.body == BodySource::None {
        spawn(shared, key, start, None);
    } else if let Some(live) = shared.live.borrow_mut().get_mut(&key) {
        live.upload = Some(Upload::new(start, &counts, &shared.body_bytes));
    }
}

/// Does what one message for the tab `tab` asks.
///
/// # Errors
/// What ends the process: a kept jar past its bound.
async fn handle(shared: &Rc<Shared>, kept: &mut [Vec<u8>; 2], tab: u32, message: ToWebClient) -> Result<(), String> {
    match message {
        ToWebClient::Start(start) => start_request(shared, tab, start).await,
        ToWebClient::RequestBody { id, bytes } => {
            let key = (tab, id);
            // A piece past the body's own bound, or past what its tab or
            // the process may hold of bodies (P08-1), is not held.
            let too_large = shared.live.borrow_mut().get_mut(&key).and_then(|live| live.upload.as_mut()).is_some_and(|upload| {
                if upload.body.len().saturating_add(bytes.len()) > stated(upload.start.body) || !upload.held.add(bytes.len()) {
                    return true;
                }
                upload.body.extend_from_slice(&bytes);
                false
            });
            if too_large {
                refuse(shared, key, failure(id, Reason::TooLarge)).await;
            }
        }
        ToWebClient::RequestBodyEnd(id) => {
            let key = (tab, id);
            let upload = shared.live.borrow_mut().get_mut(&key).and_then(|live| live.upload.take());
            match upload {
                // Bytes of a stated length are that many, no fewer.
                Some(upload) if matches!(upload.start.body, BodySource::Bytes(_)) && upload.body.len() != stated(upload.start.body) => {
                    refuse(shared, key, failure(id, Reason::Request)).await;
                }
                // Whole: no longer arriving, its bytes still held.
                Some(Upload { start, body, held, _arriving: arriving }) => {
                    drop(arriving);
                    spawn(shared, key, start, Some((body, held)));
                }
                None => {}
            }
        }
        ToWebClient::Abort(id) => {
            let key = (tab, id);
            let task = shared.live.borrow_mut().get_mut(&key).map(|live| live.task.take());
            if let Some(task) = task {
                if let Some(task) = task {
                    task.abort();
                }
                refuse(shared, key, FromWebClient::Failed { id, error: ErrorKind::Abort, reason: Reason::Aborted }).await;
            }
        }
        ToWebClient::More { id, bytes } => {
            if let Some(live) = shared.live.borrow().get(&(tab, id)) {
                live.room.add(bytes);
            }
        }
        // A context's end, and a tab's, end their requests and say nothing
        // more of them; a keepalive request goes on, in silence.
        ToWebClient::ContextCloses(context) => shared.end_all(|key, live| key.0 == tab && live.context == context),
        ToWebClient::TabCloses => {
            shared.end_all(|key, _| key.0 == tab);
            shared.tabs.borrow_mut().remove(&tab);
        }
        ToWebClient::JarKept(piece) => {
            let part = kept.get_mut(usize::from(piece.session)).ok_or("jar part")?;
            part.extend_from_slice(&piece.bytes);
            if part.len() > MAX_JAR_BYTES {
                return Err("a kept jar past its bound".to_owned());
            }
            if piece.last {
                shared.engine.jar.borrow_mut().read_written(&core::mem::take(part));
            }
        }
        ToWebClient::ForgetJar => {
            // The jar and every state kept with it: the remembered
            // preflights, and the connections and TLS sessions, which a
            // server could know the viewer by (`Pool::forget`).
            shared.engine.jar.borrow_mut().forget();
            *shared.engine.preflights.borrow_mut() = PreflightCache::default();
            shared.engine.pool.forget();
            shared.send_jar().await;
        }
        ToWebClient::SocketSend { id, binary, last, bytes } => {
            let key = (tab, id);
            // What a script hands over faster than its socket takes it is
            // bounded by its host; a host that does not keep to that
            // loses the socket.
            let flooded = shared.live.borrow().get(&key).and_then(|live| live.socket.as_ref()).is_some_and(|(commands, queued)| {
                queued.set(queued.get().saturating_add(bytes.len()));
                queued.get() > socket::MAX_QUEUED_BYTES || commands.send(Command::Send { binary, last, bytes }).is_err()
            });
            if flooded {
                if let Some(task) = shared.live.borrow_mut().get_mut(&key).and_then(|live| live.task.take()) {
                    task.abort();
                }
                refuse(shared, key, FromWebClient::SocketClosed { id, code: neoteletext_web::consts::CLOSE_TOO_BIG, reason: String::new(), clean: false })
                    .await;
            }
        }
        ToWebClient::SocketClose { id, code, reason } => {
            if let Some((commands, _)) = shared.live.borrow().get(&(tab, id)).and_then(|live| live.socket.as_ref()) {
                // A socket that has ended by itself takes no more.
                let _ = commands.send(Command::Close { code, reason });
            }
        }
    }
    Ok(())
}

/// The loop: each message from the trusted core, until its pipe ends.
async fn serve_core(shared: Rc<Shared>, mut from_core: mpsc::Receiver<FromCore>) -> Result<(), String> {
    shared.send(PROCESS_TAB, FromWebClient::Confined).await;
    let mut kept = [Vec::new(), Vec::new()];
    while let Some(read) = from_core.recv().await {
        match read {
            FromCore::Message(tab, message) => handle(&shared, &mut kept, tab, message).await?,
            FromCore::End => break,
            FromCore::Broken(error) => return Err(error),
        }
    }
    Ok(())
}

/// What a web client process is told once, at its start, by the trusted
/// core alone: its partition's channel, the token every `Start` relayed
/// to it carries, and the address space its channel was loaded from.
/// Nothing of it is ever a script host's word.
pub struct Partition<'a> {
    /// The channel identity: the address of its folder.
    pub channel: &'a str,
    /// The partition's token.
    pub token: PartitionToken,
    /// The address space the channel was loaded from.
    pub space: AddressSpace,
}

/// Runs the web client for `partition` on the process's pipes, under the
/// local access `local` the browser was started with (DEC-7466), and
/// `proxy`.
///
/// # Errors
/// When the channel is no channel identity, the trusted core sends what
/// is no message or a start with another partition's token, or the
/// runtime cannot start.
pub fn run(local: Option<LocalAccess>, proxy: Option<Proxy>, partition: &Partition<'_>) -> Result<(), String> {
    let settings = Settings::new(local, proxy, neoteletext_transport::mozilla_roots());
    run_with(settings, partition, bundled_suffixes()?, Box::new(std::io::stdin()), Box::new(std::io::stdout()))
}

/// [`run`] with the connection settings, the public suffix list and the
/// pipes, which a test replaces.
pub(crate) fn run_with(
    settings: Settings,
    partition: &Partition<'_>,
    suffixes: Suffixes,
    input: Box<dyn Read + Send>,
    output: Box<dyn Write + Send>,
) -> Result<(), String> {
    let policy = ChannelPolicy::new(partition.channel).ok_or_else(|| format!("{}: not a channel identity", partition.channel))?;
    #[cfg(test)]
    let policy = if settings.plain_channel_unheld { policy.unheld() } else { policy };
    // The gateway is made now: the proxy's name is resolved at the start
    // (DEC-637 version 4 item 3).
    drop(settings.gateway());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_io().enable_time().build().map_err(|error| error.to_string())?;
    let (to_loop, from_core) = mpsc::channel(QUEUED_MESSAGES);
    let (events, mut to_core) = mpsc::channel::<(u32, FromWebClient)>(QUEUED_MESSAGES);
    let token = partition.token;
    // The pipes block, so each has a thread; the queues between hold a
    // bounded number of messages, and a full one holds its sender back.
    std::thread::spawn(move || {
        let mut input = BufReader::new(input);
        loop {
            // A start with another partition's token is refused by the
            // reader itself, and ends the process as any error does.
            let read = match read_to_client(&mut input, &token) {
                Ok(Some((tab, message))) => FromCore::Message(tab, message),
                Ok(None) => FromCore::End,
                Err(error) => FromCore::Broken(error.to_string()),
            };
            let last = !matches!(read, FromCore::Message(..));
            if to_loop.blocking_send(read).is_err() || last {
                break;
            }
        }
    });
    let writer = std::thread::spawn(move || {
        let mut output = BufWriter::new(output);
        while let Some((tab, event)) = to_core.blocking_recv() {
            // The events of one burst go in one write.
            if write_from_client(&mut output, tab, &event).is_err() || (to_core.is_empty() && output.flush().is_err()) {
                break;
            }
        }
        let _ = output.flush();
    });
    // A page opened from disk has a jar of its own that is never kept
    // (DEC-7315 version 2, DEC-7401).
    let jar = if policy.is_file_page() { Jar::unkept(suffixes) } else { Jar::new(suffixes) };
    settings.log.send_to(events.clone());
    let shared = Rc::new(Shared {
        engine: Engine {
            policy,
            pool: Pool::new(settings),
            jar: RefCell::new(jar),
            preflights: RefCell::new(PreflightCache::default()),
            space: partition.space,
            rates: PartitionRates::new(Instant::now()),
        },
        live: RefCell::default(),
        tabs: RefCell::default(),
        events,
        keepalive_bytes: Cell::new(0),
        body_bytes: Rc::default(),
    });
    let local = tokio::task::LocalSet::new();
    let ran = local.block_on(&runtime, serve_core(shared, from_core));
    // Every task ends with the set, and with them the last senders of
    // events, so the writer writes what is queued and ends.
    drop(local);
    drop(runtime);
    let _ = writer.join();
    ran
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Room is never more than its bound at once, however much is given,
    /// and a tab's starts are a burst and then a rate.
    #[test]
    fn room_and_starts_are_bounded() {
        let room = Room::new();
        for _ in 0..4 {
            room.add(MAX_NETWORK_BUFFER_BYTES);
        }
        assert_eq!(room.bytes.get(), MAX_NETWORK_BUFFER_BYTES);
        let tab = Tab::new();
        let now = Instant::now();
        assert_eq!((0..START_BURST * 2).filter(|_| tab.admits(now)).count(), START_BURST as usize, "the burst, and no more at once");
        let later = now + Duration::from_secs(1);
        assert_eq!((0..START_BURST).filter(|_| tab.admits(later)).count(), STARTS_PER_SECOND as usize, "a second's worth after a second");
        assert_eq!(
            (0..START_BURST * 2).filter(|_| tab.admits(now + Duration::from_secs(3600))).count(),
            START_BURST as usize,
            "never more than the burst saved up"
        );
    }
}
