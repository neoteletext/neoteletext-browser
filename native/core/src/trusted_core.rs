//! The trusted core itself (design section 5, decision 56): the `Core`
//! that keeps the tabs and their channels, its helper processes, its
//! event loop, and every concern it drives, one module each below. It
//! runs confined, started by the broker (`main.rs`) with `--core`.

#[cfg(test)]
mod address_tests;
mod channels;
mod console;
mod decoder_messages;
mod fetcher_messages;
mod fonts;
mod frame_phase;
#[cfg(test)]
mod hostile_tests;
mod instruments;
mod intents;
mod invalid_packets;
mod library;
#[cfg(feature = "links")]
mod links;
mod local_access;
mod loopback;
mod navigating;
mod numbers;
mod outside;
mod page_controls;
mod page_cost;
#[cfg(feature = "phone-keyboard")]
mod phone;
mod picture;
mod processes;
mod proxy_address;
mod recording;
mod redirects;
mod regis_pointer;
#[cfg(all(test, unix))]
mod reload_tests;
mod rules;
mod run;
#[cfg(feature = "interaction")]
mod script_gate;
mod scripts;
mod selection;
mod settings;
mod sound;
mod startup;
mod strip;
#[cfg(test)]
mod test_support;
mod thumbnails;
mod timing;
#[cfg(feature = "interaction")]
mod typing;
mod updates;
mod view_source;
mod viewer_state;
#[cfg(feature = "interaction")]
mod wall_fill;
mod windows;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Duration;

use confine::broker::{Broker, Helper};
use interface_core::canvas::PageKey;
use interface_core::library::WindowGeometry;
use neoteletext::console::Console;
use neoteletext::frames;
use neoteletext::hearing::{Hearing, Send};
#[cfg(feature = "links")]
use neoteletext::links::Links;
use neoteletext::outbox::Outbox;
use neoteletext::settings::Settings;
use neoteletext::sleep::Sleep;
use protocol::decoder::{BookmarkEntry, FromDecoder};
use protocol::fetcher::FromFetcher;
use protocol::sound::FromSound;
use protocol::{ToCore, ToInterface, write_to_interface};

use crate::session::Session;

use processes::{Decoder, Fetcher};
pub(crate) use run::{given_addresses, given_local_access, run};
use windows::Shown;

/// How often timed work waits on is looked at: the console's news, a
/// channel's answer to HELLO waited on (its time-out is the input
/// session's own), and a file too large to be queued for its decoder at
/// once. It is the trusted core's own pace, not a limit on fetching,
/// refreshing or input, so requirement 2.4 (REQ-665) does not make it an
/// engine constant: nothing is fetched or sent to a channel because it
/// passes, since a file's pieces come from the broker and a file is loaded
/// at once (DEC-1762). Five times a second keeps the console and a file's
/// remainder prompt to the eye while an idle core wakes rarely
/// (decision 46).
const LOAD_INTERVAL: Duration = Duration::from_millis(200);
/// The most of a file queued for its decoder (DEC-1762): half of what may
/// wait for a process before it counts as having stopped reading, so that
/// the largest file goes in steps and an honest decoder is never given up.
const MOST_FILE_QUEUED: usize = neoteletext::outbox::MAX_QUEUED_BYTES / 2;
// A decoder may be given what was kept for it on top of a file's bytes.
const _: () = assert!(MOST_FILE_QUEUED + neoteletext::sleep::MAX_KEPT_BYTES <= neoteletext::outbox::MAX_QUEUED_BYTES);
/// How often the trusted core looks for tabs that may sleep: a tab sleeps
/// at most this long after its time is up (decision 47).
const SLEEP_CHECK: Duration = Duration::from_secs(60);
/// How long the window is still before its place is kept: a drag is one
/// write (`history-and-bookmarks.md` section 15.2).
const WINDOW_STILL: Duration = Duration::from_secs(1);

enum Event {
    /// A helper's message, with its bytes taken from the helper's budget,
    /// given back when the ticket is dropped once it is handled (finding
    /// F-10).
    Budgeted(Box<Event>, neoteletext::budget::Ticket),
    Decoded(u32, u64, FromDecoder),
    Fetched(u32, u64, FromFetcher),
    /// What opens from outside, from the broker.
    Opening(confine::broker::Opening),
    /// A fetcher process ended or broke its protocol, and why: every tab it
    /// was serving hears it (REQ-6980).
    FetcherProcessEnded(processes::FetcherRoutes, Option<String>),
    DecoderEnded(u32, u64, Option<String>),
    Intent(ToCore),
    /// The interface's frames, with when its reader read them from the
    /// pipe: the phase is relative to its reading (RULE-98 item 2), not to
    /// when the core's thread takes it.
    FramePhase(protocol::rules::FramePhase, std::time::Instant),
    InterfaceEnded(Option<String>),
    /// The broker ended: by a signal, a crash or its own end, the core has
    /// no one to start, end or wait for its helpers, and ends (TODO-2006).
    /// On Windows the core is in a job the broker holds, killed with it.
    #[cfg(unix)]
    BrokerEnded,
    /// The phone keyboard process said something, untrusted.
    /// Of the keyboard process started as the generation given.
    #[cfg(feature = "phone-keyboard")]
    Phone(u64, protocol::keyboard::FromKeyboard),
    /// The phone keyboard process of that generation ended.
    #[cfg(feature = "phone-keyboard")]
    PhoneEnded(u64, Option<String>),
    /// The sound helper said something, untrusted (decision 55).
    Sound(FromSound),
    /// The sound helper ended: the browser runs silent.
    SoundEnded(Option<String>),
    /// A decoder read another browser's bookmark file (decision 71).
    BookmarksRead(Result<(Vec<BookmarkEntry>, u32), String>),
    /// A decoder converted a picture, or did not, for the conversion of
    /// that generation (`docs/picture-tools.md`): TTI, T42 and the
    /// converter's summary, and the picture in ReGIS and NAPLPS, untrusted.
    PictureConverted(u64, Result<picture::Converted, String>),
    /// A decoder checked a font for pictures, or did not, for the check of
    /// that generation (renderer parity PAR-35): the parser's refusal,
    /// untrusted.
    FontChecked(u64, Result<(), String>),
    /// A snapshot fetcher's answer for the job given, or why it has none
    /// (REQ-6884): the bytes are untrusted and go unread to a decoder.
    SnapshotFetched(u64, Result<Vec<u8>, String>),
    /// A snapshot decoder's drawing for the job given, or why it drew none
    /// (REQ-6885), untrusted.
    SnapshotDrawn(u64, Box<Result<processes::SnapshotDrawn, String>>),
    /// The updater said something, untrusted (`installation-and-updates.md`).
    Updater(update::wire::FromUpdater),
    /// The updater ended.
    UpdaterEnded(Option<String>),
    /// A decoder wrote a message of the script link for its script host,
    /// its payload unread (`script-api.md` section 11.1): the channel,
    /// the decoder's generation, the message.
    ScriptAsked(u32, u64, protocol::script::relay::Relayed),
    /// A script host wrote a message for its decoder or its web client,
    /// its payload unread: the channel, the script host's generation.
    ScriptSaid(u32, u64, protocol::script::relay::HostOutput),
    /// A script host's output ended or broke the protocol.
    ScriptHostEnded(u32, u64, Option<String>),
    /// A script host that ended untold was waited for: the channel, its
    /// decoder's generation, and how it ended.
    ScriptHostExited(u32, u64, confine::broker::Exit),
    /// A web client wrote a message, of the web client of that
    /// generation: an answer for a script host, unread, or its own word.
    WebClientSaid(u64, protocol::web::FromClientFrame),
    /// The web client of that generation ended or broke the protocol.
    WebClientEnded(u64, Option<String>),
    /// The proxy of that address (its `url`) resolved, or did not, and why
    /// (DEC-637 version 4 item 3).
    ProxyResolved(String, Result<std::net::SocketAddr, String>),
}

/// The frame a decoder last sent of a page (animation.md ANIM-5): its
/// palette, screen colour and dots, changed in place by each rectangle
/// laid over it, and the serials of it and of the frame it was made from
/// ([`frames::Current`]).
struct DecodedFrame {
    palette: Vec<[u8; 3]>,
    screen: u8,
    dots: Vec<u8>,
    serial: u64,
    after: u64,
}

impl DecodedFrame {
    /// The frame as the frames of a window are given it.
    fn current(&self) -> frames::Current<'_> {
        frames::Current { palette: &self.palette, screen: self.screen, indices: &self.dots, serial: self.serial, after: self.after }
    }
}

struct Core {
    session: Session,
    decoders: BTreeMap<u32, Decoder>,
    /// Starts helpers, reads file channels and opens web addresses for the
    /// core (decision 56); none in a test.
    broker: Option<Arc<Broker>>,
    fetchers: BTreeMap<u32, Fetcher>,
    /// The local access the browser was started with: the list of
    /// `--allow-local-ips`, read once from the command line and given to
    /// every fetcher and web client at its start; none without the flag,
    /// and nothing on this computer or the local network is reached (the
    /// browser's DEC-7466).
    allow_local: Option<protocol::local_access::LocalAccess>,
    /// The settings and where they are kept (requirement 19.1).
    settings: Settings,
    settings_folder: Option<PathBuf>,
    /// The recording of the open tab's traffic, while the console is open
    /// (REQ-6406), and what the interface was last told of it.
    recording: recording::Slot,
    recording_sent: Option<protocol::console::RecordingView>,
    /// Why the last change the panel asked for was refused.
    refusal: Option<String>,
    /// On Windows, the administrator's command that lets the fetchers
    /// reach this computer (decision 78, TODO-1251); none elsewhere.
    loopback_exemption: Option<String>,
    /// The configured proxy's name, resolved (DEC-637 version 4 item 3).
    proxy_address: proxy_address::ProxyAddress,
    /// What the strip says, until when (requirements 19.3, 19.10).
    notice: Option<(String, std::time::Instant)>,
    /// The developer console's entries (requirement 19.9).
    console: Console,
    /// The console's Source tab (DEC-8160, REQ-8167).
    source: view_source::ViewSource,
    /// Each live channel's invalid packets and their report (REQ-1462).
    invalid: BTreeMap<u32, invalid_packets::InvalidReport>,
    events: Sender<Event>,
    frames: frames::Frames,
    /// The pick records of the pages drawn in ReGIS (DEC-6335).
    regis: neoteletext::regis::PickRecords,
    /// The pointer on a ReGIS picture (`regis_pointer.rs`).
    regis_pointing: neoteletext::regis_pointer::Pointing,
    /// Each page's picture targets as the interface was last told them
    /// (renderer parity PAR-30), for the pages whose pick record is held.
    picture_targets: BTreeMap<PageKey, Vec<protocol::regis::PictureTarget>>,
    /// The picture target the keyboard's focus is on, as the interface
    /// said, when it is one of the targets it was told.
    picture_focus: Option<(PageKey, u16)>,
    /// The channel whose decoder was last told which pages are shown.
    showing: Option<u32>,
    /// What of each channel's sound reached the interface.
    hearing: Hearing,
    /// Which tabs sleep, and what their decoders were given (decision 47).
    sleep: Sleep,
    /// The generation of the next decoder or fetcher started.
    generation: u64,
    /// The store size of each channel's decoder, when grown past the first.
    store_pages: BTreeMap<u32, usize>,
    /// When each channel's decoder was last replaced for stopping reading,
    /// within the window that counts (finding F-30).
    restarts: BTreeMap<u32, std::collections::VecDeque<std::time::Instant>>,
    /// Channels whose decoder was replaced too often: none is started for
    /// them until the tab is reloaded, which makes a new channel.
    given_up: std::collections::BTreeSet<u32>,
    /// The pages last told shown to the decoder of [`Core::showing`].
    shown_pages: Vec<u16>,
    /// The links of the pages on screen (`hyperlinks.md`).
    #[cfg(feature = "links")]
    links: Links,
    /// When the trusted core started: the clock of links, of typing and of
    /// the console.
    started: std::time::Instant,
    /// When the channels are next given data, and the other work of that
    /// pace is done, while any of it is wanted ([`Core::loading_wanted`]).
    next_load: std::time::Instant,
    /// When next to see which tabs may sleep (decision 47).
    next_sleep_check: std::time::Instant,
    /// When the decoders' processor time is next read (REQ-6626).
    next_cost_reading: std::time::Instant,
    /// Typing into a page (`interaction.md`).
    #[cfg(feature = "interaction")]
    typing: neoteletext::typing::Typing,
    /// The watch list passed to the sound helper for each channel's open
    /// page: its page and its length, which a metered report must have
    /// (page-rules.md RULE-33 item 4).
    #[cfg(feature = "interaction")]
    watching: BTreeMap<u32, (protocol::rules::PageSub, usize)>,
    /// What each tab's page costs the machine (REQ-6626).
    page_cost: page_cost::PageCost,
    /// The interface's frames (page-rules.md RULE-98): the display's
    /// refresh period, one composition and when the interface told it, on
    /// this process's clock.
    frame_phase: Option<frame_phase::Compositions>,
    /// The platform asks for reduced motion, as the interface last said
    /// (REQ-754): every decoder is told, a new one as it starts, so that it
    /// moves nothing only the receiver moves (renderer parity PAR-33).
    reduced_motion: bool,
    /// The frame each decoder last sent of each page it shows, its
    /// palette, screen colour and dots: what a changed rectangle is laid
    /// over (animation.md ANIM-5).
    decoded: BTreeMap<PageKey, DecodedFrame>,
    /// The serial of the last change of any frame in `decoded`: each
    /// change takes the next, so none is reused.
    decoded_serial: u64,
    /// The tiles of the wall being selected in turn (REQ-1559).
    #[cfg(feature = "interaction")]
    wall_fill: wall_fill::WallFill,
    /// The page the viewer opened in the active tab.
    #[cfg(feature = "interaction")]
    opened: Option<PageKey>,
    /// The phone keyboard process, while one runs.
    #[cfg(feature = "phone-keyboard")]
    phone: Option<(Helper, Outbox)>,
    /// Which keyboard process [`Core::phone`] is: its events carry it.
    #[cfg(feature = "phone-keyboard")]
    phone_generation: u64,
    /// A keyboard process the panel closed, its generation, and when it is
    /// killed if it has not ended (finding F-26).
    #[cfg(feature = "phone-keyboard")]
    phone_ending: Option<(Helper, u64, std::time::Instant)>,
    /// What the interface shows of it.
    #[cfg(feature = "phone-keyboard")]
    phone_view: protocol::keyboard::PhoneView,
    to_interface: Outbox,
    /// The sound helper's pipe, while it runs (decision 55).
    sound: Option<(Helper, Outbox)>,
    /// The sound helper's instrument processes, one for each channel
    /// identity whose views play local sounds (DEC-7773 item 2).
    instruments: instruments::InstrumentProcesses,
    /// Whether the broker is being asked to raise the sound helper's output
    /// thread (DEC-8106): one request at a time, so a sound helper that
    /// names threads without end starts no thread here for each.
    raising: Arc<std::sync::atomic::AtomicBool>,
    /// History, and the panels of history and bookmarks
    /// (`history-and-bookmarks.md`).
    library: library::Library,
    /// A window's place and size the interface reported, kept with the
    /// session once the window is still: a drag is one write
    /// (`history-and-bookmarks.md` section 15.2).
    window_moved: Option<(u32, WindowGeometry, std::time::Instant)>,
    /// The window the interface was last told the messages are for
    /// (`multiple-windows.md`).
    targeted: u32,
    /// What each window set aside shows: the frames sent, the channel told
    /// which pages are shown, and those pages.
    shown_elsewhere: BTreeMap<u32, Shown>,
    /// Windows whose views of what every window shares (the star, the
    /// bar, the settings, the remote) changed while they were set aside:
    /// sent again when next at hand.
    stale: std::collections::BTreeSet<u32>,
    /// The interface's intents name a window that is not open, as one just
    /// closed: they are not acted on until it names one that is.
    from_closed: bool,
    /// Every viewer key, and the list of channels that know the viewer
    /// (neoteletext-common's `docs/viewer-state.md`).
    viewer_state: viewer_state::ViewerState,
    /// Each input event sent described on the open page's row 0, with
    /// `--input-trace`; `None` without it.
    #[cfg(feature = "interaction")]
    input_trace: Option<neoteletext::input_trace::InputTrace>,
    /// The open page's controls (`page-controls.md`, decision 67).
    controls: page_controls::State,
    /// The session's text last written, so an unchanged one is not.
    kept_session: String,
    /// Updates (`installation-and-updates.md`).
    updates: updates::Updates,
    /// The limit on links from outside (REQ-1672 item 11).
    outside_links: neoteletext::launch::OutsideLinks,
    /// The Tools menu's picture converter (`docs/picture-tools.md`).
    picture: picture::PictureState,
    /// The fonts the viewer chose for pictures (renderer parity PAR-35).
    fonts: fonts::PictureFonts,
    /// The filmstrip's thumbnails: the store, the misses and what is
    /// fetched and drawn for them (REQ-6883, REQ-6886).
    thumbnails: thumbnails::Thumbnails,
    /// The channels' script hosts and their web clients (`scripts.rs`).
    scripts: scripts::Scripts,
    /// Each channel's bound over the log of local access (DEC-7466 item
    /// 4, REQ-7477).
    local_access_bounds: local_access::Bounds,
    /// The gate between the viewer and a page's program (`script_gate.rs`).
    #[cfg(feature = "interaction")]
    script_gate: script_gate::Gate,
}

impl Core {
    /// Milliseconds since the trusted core started.
    fn now(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Microseconds since the trusted core started: typing's clock, since
    /// the pointer's period of 1000/60 ms is no whole number of
    /// milliseconds (`neoteletext_input::pace`); also the clock of the
    /// sound's and the page cost's seconds (REQ-6626), which every build has.
    fn now_us(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    /// Sends `message` to the window at hand, telling the interface first
    /// when the window changed (`multiple-windows.md`).
    fn send(&mut self, message: &ToInterface) -> Result<(), String> {
        let window = self.session.window;
        if window != self.targeted {
            self.send_untargeted(&ToInterface::Target(window))?;
            self.targeted = window;
        }
        self.send_untargeted(message)
    }

    /// Sends a message that is no window's: one that opens or closes a
    /// window.
    fn send_untargeted(&mut self, message: &ToInterface) -> Result<(), String> {
        write_to_interface(&mut self.to_interface, message).map_err(|error| format!("cannot write to the interface: {error}"))
    }

    /// Delivers what the hearing rules decided.
    fn deliver(&mut self, sends: Vec<Send>) {
        for send in sends {
            match send {
                Send::Decoder(channel, message) => self.tell(channel, message),
                Send::Sound(message) => self.tell_sound(&message),
            }
        }
    }

    fn active_channel(&self) -> Option<u32> {
        self.session.active_tab().map(|tab| tab.channel.id)
    }

    /// The broker, which a test's core has none of.
    fn broker(&self) -> Result<&Arc<Broker>, String> {
        self.broker.as_ref().ok_or_else(|| String::from("no broker: this trusted core starts nothing"))
    }
}

impl Core {
    fn new(
        session: Session,
        allow_local: Option<protocol::local_access::LocalAccess>,
        kept: (Settings, Option<PathBuf>),
        events: Sender<Event>,
        to_interface: Outbox,
        broker: Option<Arc<Broker>>,
    ) -> Self {
        let (settings, settings_folder) = kept;
        let thumbnails = thumbnails::Thumbnails::new(settings_folder.as_deref());
        Self {
            session,
            decoders: BTreeMap::new(),
            broker,
            fetchers: BTreeMap::new(),
            allow_local,
            settings,
            settings_folder,
            recording: recording::Slot::Off,
            recording_sent: None,
            refusal: None,
            loopback_exemption: loopback::this_computers_exemption(),
            proxy_address: proxy_address::ProxyAddress::None,
            notice: None,
            invalid: BTreeMap::new(),
            console: Console::default(),
            source: view_source::ViewSource::default(),
            events,
            frames: frames::Frames::default(),
            regis: neoteletext::regis::PickRecords::default(),
            regis_pointing: neoteletext::regis_pointer::Pointing::default(),
            picture_targets: BTreeMap::new(),
            picture_focus: None,
            showing: None,
            // REQ-5524, DEC-7904 item 14 (gap M8): the total every tab's
            // sound may hold, from the machine's memory, measured once; the
            // sound helper is told the same figure when it starts.
            hearing: Hearing::new(protocol::audio::total_held_samples(confine::physical_memory())),
            sleep: Sleep::default(),
            generation: 0,
            store_pages: BTreeMap::new(),
            restarts: BTreeMap::new(),
            given_up: std::collections::BTreeSet::new(),
            shown_pages: Vec::new(),
            #[cfg(feature = "links")]
            links: Links::default(),
            started: std::time::Instant::now(),
            next_load: std::time::Instant::now(),
            next_sleep_check: std::time::Instant::now().checked_add(SLEEP_CHECK).unwrap_or_else(std::time::Instant::now),
            next_cost_reading: std::time::Instant::now(),
            #[cfg(feature = "interaction")]
            typing: neoteletext::typing::Typing::default(),
            #[cfg(feature = "interaction")]
            watching: BTreeMap::new(),
            page_cost: page_cost::PageCost::default(),
            frame_phase: None,
            reduced_motion: false,
            decoded: BTreeMap::new(),
            decoded_serial: 0,
            #[cfg(feature = "interaction")]
            wall_fill: wall_fill::WallFill::default(),
            #[cfg(feature = "interaction")]
            opened: None,
            #[cfg(feature = "phone-keyboard")]
            phone: None,
            #[cfg(feature = "phone-keyboard")]
            phone_generation: 0,
            #[cfg(feature = "phone-keyboard")]
            phone_ending: None,
            #[cfg(feature = "phone-keyboard")]
            phone_view: protocol::keyboard::PhoneView { state: protocol::keyboard::PhoneState::Finished, qr: None, pin: None },
            to_interface,
            sound: None,
            instruments: instruments::InstrumentProcesses::default(),
            raising: Arc::default(),
            library: library::Library::default(),
            window_moved: None,
            targeted: crate::session::FIRST_WINDOW,
            shown_elsewhere: BTreeMap::new(),
            stale: std::collections::BTreeSet::new(),
            from_closed: false,
            viewer_state: viewer_state::ViewerState::default(),
            #[cfg(feature = "interaction")]
            input_trace: None,
            controls: page_controls::State::default(),
            kept_session: String::new(),
            updates: updates::Updates::default(),
            outside_links: neoteletext::launch::OutsideLinks::default(),
            picture: picture::PictureState::default(),
            fonts: fonts::PictureFonts::default(),
            thumbnails,
            scripts: scripts::Scripts::default(),
            local_access_bounds: local_access::Bounds::new(),
            #[cfg(feature = "interaction")]
            script_gate: script_gate::Gate::default(),
        }
    }
}
