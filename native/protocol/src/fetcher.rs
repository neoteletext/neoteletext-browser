//! Messages from a fetcher process to the trusted core: the same framing,
//! bounds and strictness as the other messages, with kinds of their own.
//! The fetcher reads the network formats (HTTP, the contents file) through
//! the engine's web module; what it sends is
//! untrusted, and every bound is checked on arrival. The trusted core
//! passes page bytes to the channel's decoder without reading them.

use std::io::{Read, Write};
use std::time::Duration;

pub use interface_core::browser::CertificateProblem;

use crate::framing::HEADER_BYTES;
use crate::subpages::SubPageRows;
use crate::{Fields, MAX_ADDRESS, MAX_PAGE_TITLE, MAX_PAYLOAD, MAX_TAB_TITLE, ProtocolError, push_count, push_raw_text, raw_text, read_frame, write_frame};
use interface_core::channel::page_index;
#[cfg(feature = "links")]
use kinds::KIND_LINKS;
use kinds::{
    KIND_BUNDLE_SETTLED, KIND_CERTIFICATE_REFUSED, KIND_CHANNEL_LOG, KIND_CHANNEL_NAME, KIND_CONFINED, KIND_CONNECTING, KIND_CONTENTS, KIND_DENIED,
    KIND_EXCHANGE, KIND_FETCH_CONTENTS, KIND_FETCH_PAGE, KIND_FETCH_SUBPAGE, KIND_FETCH_SUBPAGES, KIND_INITIAL_PAGE, KIND_INVALID_PACKETS, KIND_NO_CONTENTS,
    KIND_NOTICE, KIND_PAGE, KIND_PAGE_REDIRECT, KIND_PROGRAM_REDIRECT, KIND_PROXY_FAILED, KIND_PUSH_VERSION, KIND_PUSHING, KIND_REDIRECTED, KIND_REFRESH,
    KIND_REFUSED, KIND_REGION, KIND_STATE_ANSWER, KIND_STATE_CHALLENGED, KIND_STATE_END_RECEIVED, KIND_STATE_KEEP_OFFERED, KIND_STATE_SEND_NONE,
    KIND_STATE_SEND_OFFER, KIND_SUBPAGES, KIND_SUBPAGES_FAILED, KIND_SUBPAGES_MISSING, KIND_TAB_LEAVES, KIND_TAB_OPENS, KIND_TIMED_OUT,
};
#[cfg(feature = "interaction")]
use kinds::{KIND_INPUT, KIND_MEASURE_ROUND_TRIP, KIND_ROUND_TRIP, KIND_SEND};
use neoteletext_core::limits::{MAX_SUBPAGES, is_sub_code};

#[cfg(feature = "broker-rules")]
pub mod arguments;
mod kinds;
mod state;
/// `version`, when it is a push protocol version the engine speaks; the
/// pipe carries no other, in either direction.
fn spoken(version: u32) -> Result<u32, ProtocolError> {
    if neoteletext_input::speaks(version) { Ok(version) } else { Err(ProtocolError::BadValue("push version")) }
}

#[cfg(test)]
mod tests;

pub use neoteletext_input::state::{Algorithm, CHALLENGE_BYTES, Lifetime, NoneReason, PUBLIC_KEY_BYTES, SIGNATURE_BYTES};
pub use state::{KEY_ID_BYTES, StateReply};

/// The engine's contents file limits (`neoteletext-web` `contents`): at
/// most 1000 lines, so at most 1000 entries, and 800 pages.
pub const MAX_ENTRIES: usize = 1000;
/// A notice for the log.
pub const MAX_NOTICE: usize = 512;
/// The longest place a DENIED record names (the engine's
/// `records::denied::MAX_PLACE`, which the fetcher asserts it equals).
pub const MAX_DENIED_PLACE: usize = 8;
/// The longest method an exchange reports: `GET` and `POST` are the
/// engine's (its `http::Method`).
pub const MAX_METHOD: usize = 8;
/// The longest address an exchange reports: the engine's `MAX_URL_LENGTH`,
/// which is the address field's limit too.
pub const MAX_EXCHANGE_URL: usize = MAX_ADDRESS;
/// The rows of a part of a page's list of sub-pages, `NNN/P.sub` (DOC-1869,
/// `ROWS_PER_PART`), which the fetcher and the trusted core assert is the
/// engine's `subpages::ROWS_PER_PART`: a part is one message, and a live
/// channel's list goes to the trusted core in parts of the same rows.
pub const ROWS_PER_PART: usize = 64;
/// The parts of the longest list: a page of 8,190 sub-pages has parts 0 to
/// 127 (DOC-1869), the engine's `subpages::MAX_PARTS`.
pub const MAX_LIST_PARTS: usize = MAX_SUBPAGES.div_ceil(ROWS_PER_PART);
/// The longest version of a list a part carries: DOC-1869's 1 to 16
/// characters, the engine's `subpages::MAX_VALIDATOR`.
pub const MAX_LIST_VERSION: usize = 16;
/// A row of a list at its longest: its sub-code, its title's length and
/// the title.
const LIST_ROW_BYTES: usize = 2 + 2 + MAX_PAGE_TITLE;
/// A list message's page, its version and its three counts.
const LIST_HEAD_BYTES: usize = 2 + 2 + MAX_LIST_VERSION + 2 + 2 + 2;
const _: () = assert!(LIST_HEAD_BYTES + ROWS_PER_PART * LIST_ROW_BYTES <= MAX_PAYLOAD, "a part of a list fits one message");
const _: () = assert!(MAX_LIST_PARTS <= u8::MAX as usize, "a part's number is a byte");
/// HTTP status codes are three digits from 100 (RFC 9110 section 15).
pub(crate) const STATUS_CODES: core::ops::RangeInclusive<u16> = 100..=599;
/// In place of a status: nothing answered.
const NO_STATUS: u16 = 0;
/// In place of a page, in a refusal of a channel's own file.
const NOT_A_PAGE: u16 = 0;
/// What a refusal's role byte says of [`RefusedFile`].
const REFUSED_CHANNEL: u8 = 0;
const REFUSED_BUNDLE: u8 = 1;
const REFUSED_CONTENTS: u8 = 2;
const REFUSED_PAGE: u8 = 3;

/// How long a fetcher whose input closed may take to send what it was
/// last told.
pub const LAST_WRITES_WAIT: Duration = Duration::from_millis(200);
/// When the trusted core ends a fetcher whose input it closed.
pub const FETCHER_END_WAIT: Duration = Duration::from_millis(400);
const _: () = assert!(LAST_WRITES_WAIT.as_millis() < FETCHER_END_WAIT.as_millis(), "the fetcher ends itself first");

/// A part's number, refused past the longest list's last part.
fn checked_part(part: u8) -> Result<u8, ProtocolError> {
    if usize::from(part) < MAX_LIST_PARTS { Ok(part) } else { Err(ProtocolError::BadValue("part of a list")) }
}

const ENTRY_SECTION: u8 = 1;
const ENTRY_PAGE: u8 = 2;

/// Where page bytes came from, and so how the decoder reads them. Each
/// is whole (a page file, a bundle or one pushed message), or the last
/// piece of a page file of packets too large for one message, but for
/// [`Origin::FetchedPacketsPiece`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Fetched, of a format the decoder detects (`text/plain`, or no
    /// media type the engine names).
    Fetched,
    /// Fetched as TTI.
    FetchedPage,
    /// Fetched as T42 packets.
    FetchedPackets,
    /// Fetched as T42 packets: a piece of a page file too large for one
    /// message, that more pieces of the same file follow (the browser's
    /// DEC-6817). The last piece is [`Origin::FetchedPackets`]: a ReGIS or
    /// NAPLPS stream the file carries is complete only then (TODO-7945).
    FetchedPacketsPiece,
    /// A WebSocket binary message: whole 42-byte packets.
    PushedPackets,
}

const ORIGIN_FETCHED: u8 = 0;
const ORIGIN_PUSHED_PACKETS: u8 = 2;
const ORIGIN_FETCHED_PAGE: u8 = 3;
const ORIGIN_FETCHED_PACKETS: u8 = 4;
const ORIGIN_FETCHED_PACKETS_PIECE: u8 = 5;

impl Origin {
    /// Whole 42-byte packets, not a TTI page or a format to detect.
    #[must_use]
    pub const fn packets(self) -> bool {
        matches!(self, Self::FetchedPackets | Self::FetchedPacketsPiece | Self::PushedPackets)
    }

    /// Its byte in a page message.
    const fn byte(self) -> u8 {
        match self {
            Self::Fetched => ORIGIN_FETCHED,
            Self::FetchedPage => ORIGIN_FETCHED_PAGE,
            Self::FetchedPackets => ORIGIN_FETCHED_PACKETS,
            Self::FetchedPacketsPiece => ORIGIN_FETCHED_PACKETS_PIECE,
            Self::PushedPackets => ORIGIN_PUSHED_PACKETS,
        }
    }
}

/// One entry of a channel's contents file, in its order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    /// A heading that starts a section of the contents.
    Section(String),
    /// A page the channel has.
    Page {
        /// Its page number.
        page: u16,
        /// Its title, not yet cleaned.
        title: String,
        /// How many sub-pages the channel's index says it has; 0 when the
        /// index does not say, as a contents file does not (DEC-6358).
        subpages: u16,
    },
}

/// The shortest interval a channel's `refresh` may declare, in seconds: the
/// engine's, which the fetcher asserts it equals (the engine's REQ-509).
pub const MIN_REFRESH_SECONDS: u32 = 5;
/// The longest.
pub const MAX_REFRESH_SECONDS: u32 = 86_400;

/// Which of a static channel's files a refusal is of, by its role alone
/// (REQ-708).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusedFile {
    /// `channel.ttx`, without which there is no channel.
    Channel,
    /// `index.t42`, whose pages can still be fetched one by one.
    Bundle,
    /// `contents.txt`, without which pages can still be fetched by number.
    Contents,
    /// A page's own file, `NNN.tti` or `NNN.t42`.
    Page(u16),
}

/// From a fetcher to the trusted core. A fetcher is untrusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FromFetcher {
    /// It is confined and running: a fetcher says this first, before it
    /// opens its channel, so the trusted core can tell one that could not
    /// start from one a channel's server ended (finding F-12).
    Confined,
    /// The channel's contents file, read.
    Contents(Vec<Entry>),
    /// Page bytes, TTI or T42, as fetched or pushed.
    Page {
        /// Fetched, or pushed and in which form.
        origin: Origin,
        /// The page file's bytes.
        bytes: Vec<u8>,
    },
    /// Something for the log, not yet cleaned.
    Notice(String),
    /// A response of a static channel was refused or none came (REQ-708):
    /// which file, and the real HTTP status, none when nothing answered. It
    /// carries no text of the server's: the trusted core says it in its own
    /// words.
    Refused {
        /// Which file.
        file: RefusedFile,
        /// The status, within [`STATUS_CODES`].
        status: Option<u16>,
    },
    /// The channel's contents file was answered with none, or failed: it
    /// lists nothing (REQ-703).
    NoContents,
    /// A static channel's bundle, `index.t42`, was answered, refused or
    /// found missing, and every page it held has been sent: a page it did
    /// not hold may now be asked for by its own file (REQ-703).
    BundleSettled,
    /// The interval the channel's `channel.ttx` declares, in seconds, for a
    /// channel with no push connection (REQ-704).
    Refresh(u32),
    /// The channel refused a selection (DOC-1961, REQ-1481),
    /// a record of its connection, not yet checked.
    Denied {
        /// Its status number.
        status: u16,
        /// The place refused, at most [`MAX_DENIED_PLACE`] bytes, as SELECT
        /// carried it; empty when the whole channel is unavailable.
        place: String,
    },
    /// A request of the channel was answered with a redirect that leaves
    /// it, not followed: the address it leads to, not yet checked (REQ-701).
    Redirected(String),
    /// A REDIRECT record of the channel's program (DOC-1960):
    /// the tab goes to this page of the channel, `sub` being a sub-code or
    /// 3F7F for the page.
    PageRedirect {
        /// The page number.
        page: u16,
        /// The sub-code.
        sub: u16,
        /// The query the place keeps, without its `?`, not yet checked.
        query: Option<String>,
    },
    /// A REDIRECT record of the channel's program naming another channel's
    /// address, not yet checked (REQ-1688).
    ProgramRedirect(String),
    /// The push protocol version of the channel's connection that is about
    /// to be said open: the one the WebSocket subprotocol the channel
    /// answered names (the engine's DEC-6953 item 1, DEC-7074 item 1). The
    /// trusted core writes HELLO in it and signs a viewer-state proof
    /// under it. A version the engine does not speak is refused.
    PushVersion(u32),
    /// The channel's push connection opened (true) or was lost: a sleeping
    /// tab keeps its fetcher while it holds one (decision 47).
    Pushing(bool),
    /// One exchange the agent made (the engine's REQ-WEB-033), for the
    /// developer console (requirement 19.9), not yet cleaned.
    Exchange {
        /// The request's method.
        method: String,
        /// The address asked for.
        url: String,
        /// The response's status code.
        status: u16,
        /// The body's bytes.
        bytes: u64,
        /// Microseconds from the request to the end of its response.
        elapsed_us: u64,
    },
    /// The proxy refused, failed or did not answer a connection
    /// (requirement 19.10). It carries nothing: the trusted core says it in
    /// its own words, so a fetcher cannot write the strip.
    ProxyFailed,
    /// A connection of the channel did not open in time: its opening, from
    /// the name's resolution to the end of the TLS handshake, ran out of
    /// its deadline (TODO-1277). It carries nothing: the trusted core says
    /// it in its own words, and it is not a certificate refused.
    TimedOut,
    /// A connection of the channel to an address on this computer or the
    /// local network, allowed or refused, for the trusted core's log (the
    /// browser's DEC-7466 item 4); its kind is always a page load.
    LocalAccess(crate::local_access::LocalAccessRecord),
    /// A connection of the channel was refused because of its certificate,
    /// and why (`certificate-errors.md`, decision 83). It names no host:
    /// the trusted core knows the fetcher's channel.
    CertificateRefused(CertificateProblem),
    /// The page numbers the channel's descriptor links elsewhere, and the
    /// services it names for `name:mpp` targets (`hyperlinks.md` section
    /// 6.4), untrusted.
    #[cfg(feature = "links")]
    Links {
        /// Its aliases.
        aliases: Vec<crate::links::Alias>,
        /// Its named services.
        services: Vec<crate::links::Service>,
    },
    /// The channel's push WebSocket opened or closed, when its descriptor
    /// says it takes input (DOC-1865): a session may start now,
    /// and whether they go encrypted.
    #[cfg(feature = "interaction")]
    Input {
        /// The socket is open.
        open: bool,
        /// It is `wss`.
        secure: bool,
    },
    /// The channel's push connection carried a `RULES_QUERY` record
    /// (page-rules.md RULE-47): the trusted core passes a `PAGE_STATE` for
    /// that page only in answer to one, once (RULE-52 item 6).
    RulesQuery {
        /// The page and sub-code asked about.
        page: crate::rules::PageSub,
        /// The query's identifier.
        identifier: u32,
    },
    /// The channel's push connection carried a `STATE_CHALLENGE` record
    /// (VS-204): the trusted core answers with [`ToFetcher::StateAnswer`]
    /// of the same `request`. It carries no channel: the core takes the
    /// channel from the fetcher's tab (VS-103).
    StateChallenged {
        /// Matches the answer to the challenge.
        request: u32,
        /// The server's challenge.
        challenge: [u8; CHALLENGE_BYTES],
        /// The channel asks for a key to be made.
        create: bool,
    },
    /// A `STATE_END` record: the channel ended the viewer's state, for the
    /// key whose identifier this is (VS-204).
    StateEndReceived {
        /// The key identifier (VS-302).
        key_id: [u8; KEY_ID_BYTES],
    },
    /// A `STATE_KEEP_OFFER` record: the channel offers to remember the
    /// viewer (VS-208).
    StateKeepOffered,
    /// A part of a page's list of sub-pages, `NNN/P.sub` (DOC-1869), as
    /// the engine's reader read it, or of a live channel's list from its
    /// SUBPAGES records: the page's version, its number of sub-pages, the
    /// place of the part's first row, a multiple of [`ROWS_PER_PART`], and
    /// at most that many rows, each a sub-code and its title, not yet
    /// cleaned, in ascending order. Parts come in any order.
    SubPages {
        /// The page.
        page: u16,
        /// The page's version, which every part of one list shares.
        version: String,
        /// The count, the first row's place and the rows.
        part: SubPageRows,
    },
    /// A part of the page's list does not exist (404 or 410). For part 0
    /// the page has no folder: its sub-pages, if any, are in its page file.
    SubPagesMissing {
        /// The page.
        page: u16,
        /// The part.
        part: u8,
    },
    /// A part of the page's list could not be fetched, or was refused.
    SubPagesFailed {
        /// The page.
        page: u16,
        /// The part.
        part: u8,
    },
    /// A log line for the channel's author from a LOG record on its push
    /// connection (the engine's `Event::Log`, DOC-1956):
    /// untrusted, for the console's Log only, as a TTI `LG` line's is.
    ChannelLog {
        /// Its level.
        level: interface_core::console::Level,
        /// The page it concerns, if any.
        page: Option<u16>,
        /// Its text, at most [`crate::decoder::MAX_CHANNEL_LOG`] bytes.
        text: String,
    },
    /// The count of invalid packets the push connection carried since it
    /// opened, each discarded (the engine's `Event::InvalidPackets`,
    /// neoteletext-common's REQ-1462): untrusted, a number for the console.
    InvalidPackets {
        /// The count.
        total: u64,
    },
    /// A live channel is opening its connection (true), or its first page
    /// arrived on it (false): the engine's `ChannelConnecting` and
    /// `ChannelLive` (DEC-1467).
    Connecting(bool),
    /// The page a channel's descriptor opens at (the engine's
    /// `Event::ServiceReady`): what a tab selects whose address names no
    /// page, before it is shown (REQ-INT-140).
    InitialPage(u16),
    /// The character set region a channel's descriptor gives, or none: the
    /// group of a page that names no group (the engine's REQ-WEB-002).
    Region(Option<u8>),
    /// The `name` the channel's `channel.ttx` gives (the engine's
    /// `Descriptor::name`), not yet cleaned, at most [`MAX_TAB_TITLE`]
    /// bytes: the tab's title (REQ-6641). None is sent for a channel with
    /// no `channel.ttx`, which gave no name.
    ChannelName(String),
    /// The channel's `channel.ttx` as the engine's descriptor reader read
    /// it, one member a line, for the developer console's Source tab
    /// (REQ-8166): untrusted, not yet cleaned, at most
    /// [`crate::source::MAX_CHANNEL_FILE_LINES`] lines of at most
    /// [`crate::source::MAX_SOURCE_LINE`] bytes. Sent after each reading of
    /// the descriptor; none for a channel with no `channel.ttx`.
    ChannelFile(Vec<String>),
    /// The push WebSocket's round trip, from a ping to its pong (the
    /// engine's `Event::RoundTrip`, `RETURN-CHANNEL.md` REQ-RCH-016), while
    /// [`ToFetcher::MeasureRoundTrip`] is on. Untrusted: the strip shows
    /// it as a number and nothing else.
    #[cfg(feature = "interaction")]
    RoundTrip {
        /// Microseconds.
        microseconds: u64,
    },
    /// A piece of a script the channel's file or a page file names, as
    /// fetched (the engine's `Event::Script`; the script API's
    /// specification section 12.5 step 1). Untrusted: the trusted core
    /// passes it to the channel's decoder unread.
    Script(crate::decoder::script::SourcePiece),
    /// A script could not be fetched (the engine's `Event::ScriptFailed`):
    /// its page runs without it.
    ScriptFailed {
        /// The channel's script, or a page's.
        level: crate::script::ContextId,
        /// The page and sub-code it was for.
        page: crate::rules::PageSub,
        /// Its name.
        name: String,
    },
    /// What the channel's fetcher answered a decoder's sound-file or
    /// stream request with (the script API's specification version 2,
    /// section 12.5 items 4 and 5). Untrusted: the trusted core passes it
    /// to the channel's decoder unread.
    Sound(crate::script::sound::SoundAnswer),
}

/// The byte of [`ToFetcher::Send`]'s `move_of` when the message is not a
/// move.
#[cfg(feature = "interaction")]
const NOT_A_MOVE: u8 = u8::MAX;
// Every contact's number is below it.
#[cfg(feature = "interaction")]
const _: () = assert!(neoteletext_input::MAX_CONTACTS <= NOT_A_MOVE as usize);

/// From the trusted core to a fetcher: input messages (requirement 4.7
/// and its one exception, 18.4), the answers to its state challenges, and
/// the catalogues and sub-pages the user's page needs (decision 112).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToFetcher {
    /// One input message for the channel's push WebSocket: whole items of
    /// the input stream, at most 4 096 bytes, read by the engine's reader on
    /// both sides (REQ-INT-133); the engine's `Input::Send` of an
    /// `InputMessage`.
    #[cfg(feature = "interaction")]
    Send {
        /// The encoded message.
        bytes: Vec<u8>,
        /// The contact whose move the message is, alone: 0 the mouse's, 1 to
        /// 9 a TOUCH's, below `MAX_CONTACTS`; `None` for any other message.
        /// The fetcher holds a move while the push socket is congested, the
        /// contact's latest replacing it (REQ-RCH-035).
        move_of: Option<u8>,
        /// More messages of the same moment follow at once: the fetcher
        /// writes them together, as one send, when the last comes
        /// (REQ-RCH-010).
        more: bool,
    },
    /// Measure the push connection's round trip (the engine's
    /// `Input::MeasureRoundTrip`, REQ-RCH-016): on while keys go to the
    /// channel, off when they stop.
    #[cfg(feature = "interaction")]
    MeasureRoundTrip(bool),
    /// The answer to [`FromFetcher::StateChallenged`] of `request`: a
    /// proof or `STATE_NONE`, sent as it is on the push connection (VS-119).
    StateAnswer {
        /// The challenge's.
        request: u32,
        /// The answer.
        reply: StateReply,
    },
    /// Send `STATE_OFFER` unprompted: a key was made or remembered through
    /// another tab of the channel (VS-111).
    StateSendOffer,
    /// Send `STATE_NONE` unprompted: the key in use was forgotten (VS-111,
    /// VS-113).
    StateSendNone(NoneReason),
    /// Fetch the channel's contents file, `contents.txt`: its listing is
    /// wanted, and is never fetched as the channel opens (REQ-703).
    FetchContents,
    /// Fetch a page's own file, conditionally when it was fetched before
    /// (the engine's `Input::FetchPage`): a page wanted that nothing else
    /// brings, or the page on screen again (REQ-703, REQ-704).
    FetchPage {
        /// The page.
        page: u16,
    },
    /// Fetch a part of a page's list of sub-pages, `NNN/P.sub` (the
    /// engine's `Input::FetchSubPages`, REQ-1888), conditionally when it was
    /// fetched before. Part 0 says whether the page has a folder.
    FetchSubPages {
        /// The page.
        page: u16,
        /// The part, below [`MAX_LIST_PARTS`].
        part: u8,
    },
    /// Fetch one sub-page: its own file in its page's folder, `NNN/SSSS.t42`
    /// or `NNN/SSSS.tti` (DEC-2116), once a part of the page's list has
    /// answered, else the page's file (the engine's `Input::FetchPage` with
    /// a sub-code, REQ-1887).
    FetchSubPage {
        /// The page.
        page: u16,
        /// The sub-page, any of the thirteen bits' values but 3F7F.
        subcode: u16,
    },
    /// A tab of the fetcher's channel and jar joins the process, under the
    /// tab number the message is written for (REQ-6980). It carries nothing
    /// else, and no address: every tab of a fetcher shows the channel the
    /// fetcher was started for (REQ-2948).
    TabOpens,
    /// The tab the message is written for leaves the process: what it was
    /// last told is sent, and its connections close (REQ-6980).
    TabLeaves,
    /// Fetch the script a page file names, from the file of that name
    /// directly in the channel's folder (the engine's `Input::FetchScript`;
    /// the script API's specification section 12.5 step 2). A script's
    /// name and never an address (REQ-2948 holds in that sense).
    FetchScript {
        /// The page and sub-code the script is for.
        page: crate::rules::PageSub,
        /// The script's name (section 12.2).
        name: String,
    },
    /// Fetch the script the channel file names for exactly this page and
    /// sub-code, when it names one (the script API's specification section
    /// 12.1: keys are exact; the engine's `UserAgent::page_script`, then
    /// `Input::FetchScript`). Asked when a sub-page is shown from a page
    /// file already held, which brings no fetch of the sub-page and so no
    /// script with it (TODO-7850): `602.t42` holds the first sub-page of a
    /// page whose others are in `602/` (creating-a-channel.md section 9).
    /// It carries the page alone; the name is the channel file's.
    FetchChannelFileScript {
        /// The page and sub-code shown.
        page: crate::rules::PageSub,
    },
    /// Fetch a sound file, or open, feed or close a request of a stream
    /// file, for the channel's decoder (the script API's specification
    /// version 2, section 12.5 items 4 and 5): by the file's name, never an
    /// address (REQ-2948).
    Sound(crate::script::sound::SoundAsk),
}

/// The most tabs one fetcher process serves (REQ-6980): the most tabs the
/// browser has.
pub const MAX_FETCHER_TABS: usize = crate::MAX_TABS;
/// The tab number of what a fetcher process says of itself, its
/// [`FromFetcher::Confined`], and never a tab's (REQ-6980).
pub const PROCESS_TAB: u32 = 0;
/// The bytes of a tab number before a message (REQ-6980).
pub(crate) const TAB_BYTES: usize = size_of::<u32>();

/// Reads the tab number before a message, or `None` at a clean end.
pub(crate) fn read_tab(input: &mut dyn Read) -> Result<Option<u32>, ProtocolError> {
    let mut tab = [0_u8; TAB_BYTES];
    match input.read_exact(&mut tab) {
        Ok(()) => Ok(Some(u32::from_be_bytes(tab))),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// A pipe that ended after a tab number, where its message must follow.
pub(crate) fn cut_short() -> ProtocolError {
    ProtocolError::Io(std::io::ErrorKind::UnexpectedEof.into())
}

/// Writes `message` for the tab `tab` of a fetcher process: the tab's
/// number, 32 bits big-endian, then the message (REQ-6980).
///
/// # Errors
/// As [`write_to_fetcher`].
pub fn write_to_fetcher_for(out: &mut dyn Write, tab: u32, message: &ToFetcher) -> Result<(), ProtocolError> {
    let mut framed = Vec::new();
    write_to_fetcher(&mut framed, message)?;
    out.write_all(&tab.to_be_bytes())?;
    out.write_all(&framed)?;
    Ok(())
}

/// Reads one message from the trusted core and the tab it names, or `None`
/// at a clean end (REQ-6980).
///
/// # Errors
/// As [`read_to_fetcher`], and when the pipe ends after a tab number.
pub fn read_to_fetcher_for(input: &mut dyn Read) -> Result<Option<(u32, ToFetcher)>, ProtocolError> {
    let Some(tab) = read_tab(input)? else { return Ok(None) };
    read_to_fetcher(input)?.map(|message| Some((tab, message))).ok_or_else(cut_short)
}

/// Writes `message` of the tab `tab`, or of the process itself as
/// [`PROCESS_TAB`], to the trusted core: the tab's number, 32 bits
/// big-endian, then the message (REQ-6980).
///
/// # Errors
/// As [`write_to_core`].
pub fn write_to_core_for(out: &mut dyn Write, tab: u32, message: &FromFetcher) -> Result<(), ProtocolError> {
    let mut framed = Vec::new();
    write_to_core(&mut framed, message)?;
    out.write_all(&tab.to_be_bytes())?;
    out.write_all(&framed)?;
    Ok(())
}

/// Reads one message from a fetcher process and the tab it names, or
/// `None` at a clean end (REQ-6980).
///
/// # Errors
/// As [`read_from_fetcher`], and when the pipe ends after a tab number.
pub fn read_from_fetcher_for(input: &mut dyn Read) -> Result<Option<(u32, FromFetcher)>, ProtocolError> {
    let Some(tab) = read_tab(input)? else { return Ok(None) };
    read_from_fetcher(input)?.map(|message| Some((tab, message))).ok_or_else(cut_short)
}

/// Moves every whole message at the front of `written`, as
/// [`write_to_fetcher`] or [`write_to_core`] wrote them, to `out`, each
/// after the number of `tab` (REQ-6980); a message not yet whole stays in
/// `written` for the bytes that complete it. It is how one tab's writer,
/// which writes messages without their tab, shares a pipe with the others.
pub fn name_tab(tab: u32, written: &mut Vec<u8>, out: &mut Vec<u8>) {
    let mut taken = 0_usize;
    while let Some(header) = written.get(taken..).and_then(|rest| rest.first_chunk::<HEADER_BYTES>()) {
        let [_, length @ ..] = *header;
        let whole = HEADER_BYTES.saturating_add(u32::from_be_bytes(length) as usize);
        let Some(message) = written.get(taken..taken.saturating_add(whole)) else { break };
        out.extend_from_slice(&tab.to_be_bytes());
        out.extend_from_slice(message);
        taken = taken.saturating_add(whole);
    }
    written.drain(..taken);
}

/// Writes a message about a channel's script or a script's sound file,
/// and gives its kind.
fn push_script_message(payload: &mut Vec<u8>, message: &FromFetcher) -> Result<u8, ProtocolError> {
    match message {
        FromFetcher::Script(piece) => crate::decoder::script::push_piece(payload, piece).map(|()| kinds::KIND_SCRIPT),
        FromFetcher::ScriptFailed { level, page, name } => {
            payload.push(level.code());
            crate::decoder::script::push_named(payload, *page, name).map(|()| kinds::KIND_SCRIPT_FAILED)
        }
        FromFetcher::Sound(answer) => answer.write(payload).map(|()| kinds::KIND_SOUND),
        _ => Err(ProtocolError::BadValue("not a script message")),
    }
}

/// Reads a message about a channel's script.
fn read_script_message(kind: u8, fields: &mut Fields<'_>) -> Result<FromFetcher, ProtocolError> {
    if kind == kinds::KIND_SCRIPT {
        return crate::decoder::script::read_piece(fields).map(FromFetcher::Script);
    }
    let level = crate::script::ContextId::of(fields.u8()?)?;
    let (page, name) = crate::decoder::script::read_named(fields)?;
    Ok(FromFetcher::ScriptFailed { level, page, name })
}

/// # Errors
/// When writing fails or the message breaks a bound.
pub fn write_to_fetcher(out: &mut dyn Write, message: &ToFetcher) -> Result<(), ProtocolError> {
    match message {
        #[cfg(feature = "interaction")]
        ToFetcher::Send { bytes, move_of, more } => {
            crate::interaction::check_message(bytes)?;
            if let Some(contact) = move_of {
                crate::interaction::check_move(bytes, *contact)?;
            }
            let mut payload = vec![move_of.unwrap_or(NOT_A_MOVE), u8::from(*more)];
            payload.extend_from_slice(bytes);
            write_frame(out, KIND_SEND, &payload)
        }
        #[cfg(feature = "interaction")]
        ToFetcher::MeasureRoundTrip(on) => write_frame(out, KIND_MEASURE_ROUND_TRIP, &[u8::from(*on)]),
        ToFetcher::StateAnswer { .. } | ToFetcher::StateSendOffer | ToFetcher::StateSendNone(_) => {
            let mut payload = Vec::new();
            let kind = state::push_to_fetcher(&mut payload, message)?;
            write_frame(out, kind, &payload)
        }
        ToFetcher::FetchContents => write_frame(out, KIND_FETCH_CONTENTS, &[]),
        ToFetcher::TabOpens => write_frame(out, KIND_TAB_OPENS, &[]),
        ToFetcher::TabLeaves => write_frame(out, KIND_TAB_LEAVES, &[]),
        ToFetcher::FetchPage { page } => {
            crate::fields::check_page(*page)?;
            write_frame(out, KIND_FETCH_PAGE, &page.to_be_bytes())
        }
        ToFetcher::FetchSubPages { page, part } => {
            crate::fields::check_page(*page)?;
            let mut payload = page.to_be_bytes().to_vec();
            payload.push(checked_part(*part)?);
            write_frame(out, KIND_FETCH_SUBPAGES, &payload)
        }
        ToFetcher::FetchSubPage { page, subcode } => {
            crate::fields::check_page(*page)?;
            if !crate::decoder::names_one_subpage(*subcode) {
                return Err(ProtocolError::BadValue("sub-code"));
            }
            let mut payload = page.to_be_bytes().to_vec();
            payload.extend_from_slice(&subcode.to_be_bytes());
            write_frame(out, KIND_FETCH_SUBPAGE, &payload)
        }
        ToFetcher::FetchScript { page, name } => {
            let mut payload = Vec::new();
            crate::decoder::script::push_named(&mut payload, *page, name)?;
            write_frame(out, kinds::KIND_FETCH_SCRIPT, &payload)
        }
        ToFetcher::FetchChannelFileScript { page } => {
            let mut payload = Vec::new();
            crate::rules::push_page_sub(&mut payload, *page)?;
            write_frame(out, kinds::KIND_FETCH_CHANNEL_FILE_SCRIPT, &payload)
        }
        ToFetcher::Sound(ask) => {
            let mut payload = Vec::new();
            ask.write(&mut payload)?;
            write_frame(out, kinds::KIND_FETCH_SOUND, &payload)
        }
    }
}

/// Reads one message from the trusted core, or `None` at a clean end.
///
/// # Errors
/// On input errors, any other kind, and anything out of bounds.
pub fn read_to_fetcher(input: &mut dyn Read) -> Result<Option<ToFetcher>, ProtocolError> {
    let Some((kind, payload)) = read_frame(input)? else { return Ok(None) };
    let mut fields = Fields::new(&payload);
    let message = match kind {
        #[cfg(feature = "interaction")]
        KIND_SEND => {
            let move_of = match fields.u8()? {
                NOT_A_MOVE => None,
                contact => Some(contact),
            };
            let more = fields.flag("more")?;
            let bytes = fields.take(fields.remaining())?.to_vec();
            crate::interaction::check_message(&bytes)?;
            if let Some(contact) = move_of {
                crate::interaction::check_move(&bytes, contact)?;
            }
            ToFetcher::Send { bytes, move_of, more }
        }
        #[cfg(feature = "interaction")]
        KIND_MEASURE_ROUND_TRIP => ToFetcher::MeasureRoundTrip(fields.flag("measure")?),
        KIND_STATE_ANSWER | KIND_STATE_SEND_OFFER | KIND_STATE_SEND_NONE => state::read_to_fetcher(kind, &mut fields)?,
        KIND_FETCH_CONTENTS => ToFetcher::FetchContents,
        KIND_TAB_OPENS => ToFetcher::TabOpens,
        KIND_TAB_LEAVES => ToFetcher::TabLeaves,
        KIND_FETCH_PAGE => ToFetcher::FetchPage { page: fields.channel_page()? },
        KIND_FETCH_SUBPAGES => ToFetcher::FetchSubPages { page: fields.channel_page()?, part: checked_part(fields.u8()?)? },
        KIND_FETCH_SUBPAGE => {
            let page = fields.channel_page()?;
            let subcode = fields.u16()?;
            if !crate::decoder::names_one_subpage(subcode) {
                return Err(ProtocolError::BadValue("sub-code"));
            }
            ToFetcher::FetchSubPage { page, subcode }
        }
        kinds::KIND_FETCH_SCRIPT => {
            let (page, name) = crate::decoder::script::read_named(&mut fields)?;
            ToFetcher::FetchScript { page, name }
        }
        kinds::KIND_FETCH_CHANNEL_FILE_SCRIPT => ToFetcher::FetchChannelFileScript { page: crate::rules::read_page_sub(&mut fields)? },
        kinds::KIND_FETCH_SOUND => ToFetcher::Sound(crate::script::sound::SoundAsk::read(&mut fields)?),
        other => return Err(ProtocolError::UnknownKind(other)),
    };
    fields.end()?;
    Ok(Some(message))
}

/// A live channel's message beyond its pages: its payload, and its kind.
/// Whether a REDIRECT record's page and sub-code are ones this browser can
/// show: the engine's rules (DOC-1960) let a channel name a
/// page with letters, which it has no slot for.
#[must_use]
pub fn redirect_in_bounds(page: u16, sub: u16) -> bool {
    interface_core::channel::is_channel_page(page) && is_sub_code(sub)
}

/// A REDIRECT record's page and sub-code, checked again on each side.
fn check_redirect(page: u16, sub: u16) -> Result<(), ProtocolError> {
    if redirect_in_bounds(page, sub) { Ok(()) } else { Err(ProtocolError::BadValue("redirect page")) }
}

fn push_live_message(payload: &mut Vec<u8>, message: &FromFetcher) -> Result<u8, ProtocolError> {
    Ok(match message {
        FromFetcher::ChannelLog { level, page, text } => {
            payload.push(crate::console::level_byte(*level));
            if let Some(page) = page {
                crate::fields::check_page(*page)?;
            }
            payload.extend_from_slice(&page.unwrap_or(crate::decoder::NO_PAGE).to_be_bytes());
            push_raw_text(payload, text, crate::decoder::MAX_CHANNEL_LOG);
            KIND_CHANNEL_LOG
        }
        FromFetcher::InvalidPackets { total } => {
            payload.extend_from_slice(&total.to_be_bytes());
            KIND_INVALID_PACKETS
        }
        FromFetcher::Connecting(connecting) => {
            payload.push(u8::from(*connecting));
            KIND_CONNECTING
        }
        FromFetcher::InitialPage(page) => {
            payload.extend_from_slice(&page.to_be_bytes());
            KIND_INITIAL_PAGE
        }
        FromFetcher::Region(region) => {
            crate::decoder::push_region(payload, *region)?;
            KIND_REGION
        }
        FromFetcher::ChannelName(name) => {
            push_raw_text(payload, name, MAX_TAB_TITLE);
            KIND_CHANNEL_NAME
        }
        FromFetcher::ChannelFile(lines) => {
            crate::source::push_channel_file(payload, lines)?;
            kinds::KIND_CHANNEL_FILE
        }
        FromFetcher::Redirected(address) => {
            push_raw_text(payload, address, MAX_ADDRESS);
            KIND_REDIRECTED
        }
        FromFetcher::PageRedirect { page, sub, query } => {
            check_redirect(*page, *sub)?;
            payload.extend_from_slice(&page.to_be_bytes());
            payload.extend_from_slice(&sub.to_be_bytes());
            push_raw_text(payload, query.as_deref().unwrap_or_default(), MAX_ADDRESS);
            KIND_PAGE_REDIRECT
        }
        FromFetcher::ProgramRedirect(address) => {
            push_raw_text(payload, address, MAX_ADDRESS);
            KIND_PROGRAM_REDIRECT
        }
        FromFetcher::Denied { status, place } => {
            payload.extend_from_slice(&status.to_be_bytes());
            push_raw_text(payload, place, MAX_DENIED_PLACE);
            KIND_DENIED
        }
        _ => return Err(ProtocolError::BadValue("not a live channel's message")),
    })
}

/// Reads a live channel's message beyond its pages, of `kind`.
fn read_live_message(kind: u8, fields: &mut Fields<'_>) -> Result<FromFetcher, ProtocolError> {
    Ok(match kind {
        KIND_CHANNEL_LOG => {
            let level = crate::console::level_from_byte(fields.u8()?)?;
            let page = match fields.u16()? {
                crate::decoder::NO_PAGE => None,
                page => Some(crate::fields::check_page(page).map(|()| page)?),
            };
            FromFetcher::ChannelLog { level, page, text: raw_text(fields, crate::decoder::MAX_CHANNEL_LOG, "log line too long")? }
        }
        KIND_INVALID_PACKETS => FromFetcher::InvalidPackets { total: u64::from_be_bytes(fields.array()?) },
        KIND_CONNECTING => FromFetcher::Connecting(fields.flag("connecting")?),
        KIND_INITIAL_PAGE => {
            let page = u16::from_be_bytes(fields.array()?);
            page_index(page).ok_or(ProtocolError::BadValue("page number"))?;
            FromFetcher::InitialPage(page)
        }
        KIND_REGION => FromFetcher::Region(crate::decoder::read_region(fields)?),
        KIND_CHANNEL_NAME => FromFetcher::ChannelName(raw_text(fields, MAX_TAB_TITLE, "name too long")?),
        kinds::KIND_CHANNEL_FILE => FromFetcher::ChannelFile(crate::source::read_channel_file(fields)?),
        KIND_REDIRECTED => FromFetcher::Redirected(raw_text(fields, MAX_ADDRESS, "address too long")?),
        KIND_PAGE_REDIRECT => {
            let (page, sub) = (fields.u16()?, fields.u16()?);
            check_redirect(page, sub)?;
            let query = raw_text(fields, MAX_ADDRESS, "query too long")?;
            FromFetcher::PageRedirect { page, sub, query: (!query.is_empty()).then_some(query) }
        }
        KIND_PROGRAM_REDIRECT => FromFetcher::ProgramRedirect(raw_text(fields, MAX_ADDRESS, "address too long")?),
        KIND_DENIED => FromFetcher::Denied { status: fields.u16()?, place: raw_text(fields, MAX_DENIED_PLACE, "text too long")? },
        other => return Err(ProtocolError::UnknownKind(other)),
    })
}

/// Writes a part of a page's list: the page, the version and the rows,
/// each held to a part's bounds; returns its kind.
fn push_list_part(payload: &mut Vec<u8>, page: u16, version: &str, part: &SubPageRows) -> Result<u8, ProtocolError> {
    crate::fields::check_page(page)?;
    payload.extend_from_slice(&page.to_be_bytes());
    if version.len() > MAX_LIST_VERSION {
        return Err(ProtocolError::BadValue("version too long"));
    }
    push_raw_text(payload, version, MAX_LIST_VERSION);
    if usize::from(part.first) % ROWS_PER_PART != 0 {
        return Err(ProtocolError::BadValue("a part's first place"));
    }
    crate::subpages::push_rows(payload, part, ROWS_PER_PART, |payload, title| {
        push_raw_text(payload, title, MAX_PAGE_TITLE);
        Ok(())
    })?;
    Ok(KIND_SUBPAGES)
}

/// A static channel's message about its files: its payload, and its kind.
fn push_static_message(payload: &mut Vec<u8>, message: &FromFetcher) -> Result<u8, ProtocolError> {
    Ok(match message {
        FromFetcher::SubPagesMissing { page, part } | FromFetcher::SubPagesFailed { page, part } => {
            crate::fields::check_page(*page)?;
            payload.extend_from_slice(&page.to_be_bytes());
            payload.push(checked_part(*part)?);
            if matches!(message, FromFetcher::SubPagesMissing { .. }) { KIND_SUBPAGES_MISSING } else { KIND_SUBPAGES_FAILED }
        }
        FromFetcher::NoContents => KIND_NO_CONTENTS,
        FromFetcher::BundleSettled => KIND_BUNDLE_SETTLED,
        FromFetcher::Refresh(seconds) => {
            if !(MIN_REFRESH_SECONDS..=MAX_REFRESH_SECONDS).contains(seconds) {
                return Err(ProtocolError::BadValue("refresh"));
            }
            payload.extend_from_slice(&seconds.to_be_bytes());
            KIND_REFRESH
        }
        FromFetcher::Refused { file, status } => {
            if status.is_some_and(|status| !STATUS_CODES.contains(&status)) {
                return Err(ProtocolError::BadValue("status"));
            }
            let (role, page) = match file {
                RefusedFile::Channel => (REFUSED_CHANNEL, NOT_A_PAGE),
                RefusedFile::Bundle => (REFUSED_BUNDLE, NOT_A_PAGE),
                RefusedFile::Contents => (REFUSED_CONTENTS, NOT_A_PAGE),
                RefusedFile::Page(page) => {
                    crate::fields::check_page(*page)?;
                    (REFUSED_PAGE, *page)
                }
            };
            payload.push(role);
            payload.extend_from_slice(&page.to_be_bytes());
            payload.extend_from_slice(&status.unwrap_or(NO_STATUS).to_be_bytes());
            KIND_REFUSED
        }
        _ => return Err(ProtocolError::BadValue("not a static channel's message")),
    })
}

/// Reads a static channel's message about its files, of `kind`.
fn read_static_message(kind: u8, fields: &mut Fields<'_>) -> Result<FromFetcher, ProtocolError> {
    Ok(match kind {
        KIND_SUBPAGES_MISSING => FromFetcher::SubPagesMissing { page: fields.channel_page()?, part: checked_part(fields.u8()?)? },
        KIND_SUBPAGES_FAILED => FromFetcher::SubPagesFailed { page: fields.channel_page()?, part: checked_part(fields.u8()?)? },
        KIND_NO_CONTENTS => FromFetcher::NoContents,
        KIND_BUNDLE_SETTLED => FromFetcher::BundleSettled,
        KIND_REFRESH => {
            let seconds = u32::from_be_bytes(fields.array()?);
            if !(MIN_REFRESH_SECONDS..=MAX_REFRESH_SECONDS).contains(&seconds) {
                return Err(ProtocolError::BadValue("refresh"));
            }
            FromFetcher::Refresh(seconds)
        }
        KIND_REFUSED => {
            let role = fields.u8()?;
            let page = fields.u16()?;
            let file = match (role, page) {
                (REFUSED_CHANNEL, NOT_A_PAGE) => RefusedFile::Channel,
                (REFUSED_BUNDLE, NOT_A_PAGE) => RefusedFile::Bundle,
                (REFUSED_CONTENTS, NOT_A_PAGE) => RefusedFile::Contents,
                (REFUSED_PAGE, page) => {
                    crate::fields::check_page(page)?;
                    RefusedFile::Page(page)
                }
                _ => return Err(ProtocolError::BadValue("refused file")),
            };
            let status = match fields.u16()? {
                NO_STATUS => None,
                status if STATUS_CODES.contains(&status) => Some(status),
                _ => return Err(ProtocolError::BadValue("status")),
            };
            FromFetcher::Refused { file, status }
        }
        other => return Err(ProtocolError::UnknownKind(other)),
    })
}

/// # Errors
/// When writing fails or the message breaks a bound.
pub fn write_to_core(out: &mut dyn Write, message: &FromFetcher) -> Result<(), ProtocolError> {
    let mut payload = Vec::new();
    let kind = match message {
        FromFetcher::Contents(entries) => {
            push_count(&mut payload, entries.len(), MAX_ENTRIES, "too many entries")?;
            for entry in entries {
                match entry {
                    Entry::Section(title) => {
                        payload.push(ENTRY_SECTION);
                        push_raw_text(&mut payload, title, MAX_PAGE_TITLE);
                    }
                    Entry::Page { page, title, subpages } => {
                        payload.push(ENTRY_PAGE);
                        payload.extend_from_slice(&page.to_be_bytes());
                        payload.extend_from_slice(&subpages.to_be_bytes());
                        push_raw_text(&mut payload, title, MAX_PAGE_TITLE);
                    }
                }
            }
            KIND_CONTENTS
        }
        FromFetcher::Page { origin, bytes } => {
            if bytes.len() >= MAX_PAYLOAD {
                return Err(ProtocolError::TooLong(bytes.len()));
            }
            payload.push(origin.byte());
            payload.extend_from_slice(bytes);
            KIND_PAGE
        }
        FromFetcher::Notice(text) => {
            push_raw_text(&mut payload, text, MAX_NOTICE);
            KIND_NOTICE
        }
        #[cfg(feature = "links")]
        FromFetcher::Links { aliases, services } => {
            crate::links::push_channel_links(&mut payload, aliases, services)?;
            KIND_LINKS
        }
        #[cfg(feature = "interaction")]
        FromFetcher::Input { open, secure } => {
            payload.push(u8::from(*open) | (u8::from(*secure) << 1));
            KIND_INPUT
        }
        FromFetcher::RulesQuery { page, identifier } => crate::rules::push_query(&mut payload, *page, *identifier).map(|()| kinds::KIND_RULES_QUERY)?,
        FromFetcher::PushVersion(version) => spoken(*version).map(|version| payload.extend_from_slice(&version.to_be_bytes())).map(|()| KIND_PUSH_VERSION)?,
        FromFetcher::Pushing(open) => {
            payload.push(u8::from(*open));
            KIND_PUSHING
        }
        FromFetcher::Exchange { method, url, status, bytes, elapsed_us } => {
            if !STATUS_CODES.contains(status) {
                return Err(ProtocolError::BadValue("status"));
            }
            push_raw_text(&mut payload, method, MAX_METHOD);
            push_raw_text(&mut payload, url, MAX_EXCHANGE_URL);
            payload.extend_from_slice(&status.to_be_bytes());
            payload.extend_from_slice(&bytes.to_be_bytes());
            payload.extend_from_slice(&elapsed_us.to_be_bytes());
            KIND_EXCHANGE
        }
        FromFetcher::Confined => KIND_CONFINED,
        FromFetcher::ProxyFailed => KIND_PROXY_FAILED,
        FromFetcher::TimedOut => KIND_TIMED_OUT,
        FromFetcher::LocalAccess(record) => record.write(&mut payload).map(|()| kinds::KIND_LOCAL_ACCESS)?,
        FromFetcher::CertificateRefused(problem) => {
            payload.push(crate::problem_code(*problem));
            KIND_CERTIFICATE_REFUSED
        }
        FromFetcher::StateChallenged { .. } | FromFetcher::StateEndReceived { .. } | FromFetcher::StateKeepOffered => {
            state::push_from_fetcher(&mut payload, message)?
        }
        FromFetcher::SubPages { page, version, part } => push_list_part(&mut payload, *page, version, part)?,
        FromFetcher::Script(_) | FromFetcher::ScriptFailed { .. } | FromFetcher::Sound(_) => push_script_message(&mut payload, message)?,
        FromFetcher::SubPagesMissing { .. }
        | FromFetcher::SubPagesFailed { .. }
        | FromFetcher::Refused { .. }
        | FromFetcher::NoContents
        | FromFetcher::BundleSettled
        | FromFetcher::Refresh(_) => push_static_message(&mut payload, message)?,
        #[cfg(feature = "interaction")]
        FromFetcher::RoundTrip { microseconds } => {
            payload.extend_from_slice(&microseconds.to_be_bytes());
            KIND_ROUND_TRIP
        }
        FromFetcher::ChannelLog { .. }
        | FromFetcher::InvalidPackets { .. }
        | FromFetcher::Connecting(_)
        | FromFetcher::InitialPage(_)
        | FromFetcher::Region(_)
        | FromFetcher::ChannelName(_)
        | FromFetcher::ChannelFile(_)
        | FromFetcher::Redirected(_)
        | FromFetcher::PageRedirect { .. }
        | FromFetcher::ProgramRedirect(_)
        | FromFetcher::Denied { .. } => push_live_message(&mut payload, message)?,
    };
    write_frame(out, kind, &payload)
}

/// Reads one message from a fetcher, or `None` at a clean end.
///
/// # Errors
/// On input errors, a kind a fetcher may not send, and any payload that is
/// malformed or out of bounds.
pub fn read_from_fetcher(input: &mut dyn Read) -> Result<Option<FromFetcher>, ProtocolError> {
    let Some((kind, payload)) = read_frame(input)? else { return Ok(None) };
    let mut fields = Fields::new(&payload);
    let message = match kind {
        KIND_CONTENTS => {
            let count = fields.count_u16(MAX_ENTRIES, "too many entries")?;
            let entries = (0..count)
                .map(|_| match fields.u8()? {
                    ENTRY_SECTION => Ok(Entry::Section(raw_text(&mut fields, MAX_PAGE_TITLE, "text too long")?)),
                    ENTRY_PAGE => {
                        let page = fields.channel_page()?;
                        let subpages = fields.u16()?;
                        if usize::from(subpages) > MAX_SUBPAGES {
                            return Err(ProtocolError::BadValue("sub-pages"));
                        }
                        Ok(Entry::Page { page, title: raw_text(&mut fields, MAX_PAGE_TITLE, "text too long")?, subpages })
                    }
                    _ => Err(ProtocolError::BadValue("contents entry")),
                })
                .collect::<Result<_, _>>()?;
            FromFetcher::Contents(entries)
        }
        KIND_PAGE => {
            let origin = match fields.u8()? {
                ORIGIN_FETCHED => Origin::Fetched,
                ORIGIN_FETCHED_PAGE => Origin::FetchedPage,
                ORIGIN_FETCHED_PACKETS => Origin::FetchedPackets,
                ORIGIN_FETCHED_PACKETS_PIECE => Origin::FetchedPacketsPiece,
                ORIGIN_PUSHED_PACKETS => Origin::PushedPackets,
                _ => return Err(ProtocolError::BadValue("page origin")),
            };
            FromFetcher::Page { origin, bytes: fields.take(fields.remaining())?.to_vec() }
        }
        KIND_NOTICE => FromFetcher::Notice(raw_text(&mut fields, MAX_NOTICE, "text too long")?),
        #[cfg(feature = "links")]
        KIND_LINKS => {
            let (aliases, services) = crate::links::read_channel_links(&mut fields)?;
            FromFetcher::Links { aliases, services }
        }
        #[cfg(feature = "interaction")]
        KIND_INPUT => {
            let flags = fields.u8()?;
            if flags > 3 {
                return Err(ProtocolError::BadValue("input flags"));
            }
            FromFetcher::Input { open: flags & 1 != 0, secure: flags & 2 != 0 }
        }
        kinds::KIND_RULES_QUERY => FromFetcher::RulesQuery { page: crate::rules::read_page_sub(&mut fields)?, identifier: fields.u32()? },
        KIND_PUSH_VERSION => FromFetcher::PushVersion(spoken(fields.u32()?)?),
        KIND_PUSHING => FromFetcher::Pushing(fields.flag("pushing")?),
        KIND_EXCHANGE => {
            let method = raw_text(&mut fields, MAX_METHOD, "text too long")?;
            if method.is_empty() || !method.bytes().all(|byte| byte.is_ascii_uppercase()) {
                return Err(ProtocolError::BadValue("method"));
            }
            let url = raw_text(&mut fields, MAX_EXCHANGE_URL, "text too long")?;
            let status = fields.u16()?;
            if !STATUS_CODES.contains(&status) {
                return Err(ProtocolError::BadValue("status"));
            }
            let bytes = u64::from_be_bytes(fields.array()?);
            let elapsed_us = u64::from_be_bytes(fields.array()?);
            FromFetcher::Exchange { method, url, status, bytes, elapsed_us }
        }
        KIND_CONFINED => FromFetcher::Confined,
        KIND_PROXY_FAILED => FromFetcher::ProxyFailed,
        KIND_TIMED_OUT => FromFetcher::TimedOut,
        kinds::KIND_LOCAL_ACCESS => FromFetcher::LocalAccess(crate::local_access::LocalAccessRecord::read(&mut fields)?),
        KIND_CERTIFICATE_REFUSED => FromFetcher::CertificateRefused(crate::problem_of(fields.u8()?).ok_or(ProtocolError::BadValue("certificate problem"))?),
        KIND_STATE_CHALLENGED | KIND_STATE_END_RECEIVED | KIND_STATE_KEEP_OFFERED => state::read_from_fetcher(kind, &mut fields)?,
        KIND_SUBPAGES => {
            let page = fields.channel_page()?;
            let version = raw_text(&mut fields, MAX_LIST_VERSION, "version too long")?;
            let part = crate::subpages::read_rows(&mut fields, ROWS_PER_PART, |fields| raw_text(fields, MAX_PAGE_TITLE, "title too long"))?;
            if usize::from(part.first) % ROWS_PER_PART != 0 {
                return Err(ProtocolError::BadValue("a part's first place"));
            }
            FromFetcher::SubPages { page, version, part }
        }
        KIND_SUBPAGES_MISSING | KIND_SUBPAGES_FAILED | KIND_REFUSED | KIND_NO_CONTENTS | KIND_BUNDLE_SETTLED | KIND_REFRESH => {
            read_static_message(kind, &mut fields)?
        }
        kinds::KIND_SCRIPT | kinds::KIND_SCRIPT_FAILED => read_script_message(kind, &mut fields)?,
        kinds::KIND_SOUND => FromFetcher::Sound(crate::script::sound::SoundAnswer::read(&mut fields)?),
        #[cfg(feature = "interaction")]
        KIND_ROUND_TRIP => FromFetcher::RoundTrip { microseconds: u64::from_be_bytes(fields.array()?) },
        KIND_CHANNEL_LOG
        | KIND_INVALID_PACKETS
        | KIND_CONNECTING
        | KIND_INITIAL_PAGE
        | KIND_REGION
        | KIND_CHANNEL_NAME
        | kinds::KIND_CHANNEL_FILE
        | KIND_REDIRECTED
        | KIND_PAGE_REDIRECT
        | KIND_PROGRAM_REDIRECT
        | KIND_DENIED => read_live_message(kind, &mut fields)?,
        other => return Err(ProtocolError::UnknownKind(other)),
    };
    fields.end()?;
    Ok(Some(message))
}
