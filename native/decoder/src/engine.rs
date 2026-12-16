//! The engine for one channel: it reads the channel's bytes, keeps its
//! pages, reports which have arrived or changed, and renders them.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant as Clock;

use interface_core::canvas::{PAGE_HEIGHT, PAGE_WIDTH};
use interface_core::channel::PAGES;
use neoteletext_audio::{LEVEL_B_MINIMUM, MIN_OPUS_DECODERS, ReceiverLimits};
use neoteletext_core::acq::{Decoder, StoredPage};
use neoteletext_core::config::Config;
use neoteletext_core::consts::COLUMNS;
use neoteletext_core::consts::{ENHANCEMENT_PACKETS_LEVEL_35, MAGAZINES, MOT_PACKETS};
use neoteletext_core::render::{DamageTracker, FlashPhase};
use neoteletext_formats::detect::{AutoConfig, AutoReader, Format};
use neoteletext_formats::t42::T42Variant;
use neoteletext_image::palette::Rgba;
use protocol::audio::Audio;
use protocol::decoder::{FIRST_STORE_PAGES, MAX_STORE_PAGES, View};
use std::cell::RefCell;

#[cfg(feature = "interaction")]
use crate::InputRecords;
use crate::PageCache;
use crate::changes::Changes;
#[cfg(feature = "links")]
use crate::links;
use crate::voice_sink::Outbox;
use crate::{Changed, FlashRates};

mod animation;
#[cfg(test)]
mod animation_tests;
mod feed;
#[cfg(test)]
mod font_tests;
#[cfg(test)]
mod painting_tests;
mod render;
mod rules;
pub mod script;
pub mod script_locals;
#[cfg(test)]
mod script_locals_tests;
pub mod script_reports;
pub mod script_sound;
#[cfg(test)]
mod script_tests;
#[cfg(test)]
mod side_table_tests;
mod snapshot;
#[cfg(test)]
mod snapshot_tests;
mod source;
#[cfg(test)]
mod source_tests;
#[cfg(test)]
mod sprite_pixel_tests;
mod storage;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod wire_vectors_tests;

use feed::ReceiverRow;
pub(crate) use render::GLYPHS;
pub use snapshot::Snapshot;

/// A log line the channel wrote for its author.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelLog {
    /// Its level.
    pub level: interface_core::console::Level,
    /// The page it followed, as `0xMPP`.
    pub page: Option<u16>,
    /// Its text, checked by the engine.
    pub text: String,
}

/// Packets kept for enhancement pages: the Level 3.5 total of EN 300 706
/// Annex E.8 plus the eight Magazine Organization Tables, as the engine's
/// sessions keep.
const ENHANCEMENT_PACKETS: usize = ENHANCEMENT_PACKETS_LEVEL_35 + MAGAZINES * MOT_PACKETS;
/// Enhancement sub-pages: one for every eight packets, plus the eight tables.
const ENHANCEMENT_SUB_PAGES: usize = ENHANCEMENT_PACKETS_LEVEL_35 / 8 + MAGAZINES;
/// Microseconds between packets of a stream with no time stamps: one
/// television line, so the page timeout never fires between packets.
const LINE_PERIOD_US: u64 = 64;
/// Every row of the screen (the renderer's bitmask of rows to draw).
const ALL_ROWS: u32 = u32::MAX;
/// What shows through transparent areas: black, as on a television.
const PICTURE: Rgba = Rgba::opaque(0, 0, 0);
const PAGE_DOTS: usize = PAGE_WIDTH as usize * PAGE_HEIGHT as usize;
#[cfg(feature = "links")]
const FASTEXT_ROW: usize = 24;

/// The audio store of a desktop receiver (the engine's REQ-AUD-017, Level
/// B): 4 MB of compressed sound, 256 sounds and 8 records being reassembled.
const AUDIO_ARENA: usize = 4 * 1024 * 1024;
const AUDIO_OBJECTS: usize = 256;
const AUDIO_RECORDS: usize = 8;
/// The memory the decoder lends its audio receiver for the further devices
/// scripts start beside each channel's own (the engine's
/// `Receiver::add_device_table`, DEC-7904 items 6 and 14, gap M6): one
/// sixty-fourth of the receiver's arena, so the table costs at most 1.6 %
/// of what the receiver already holds. It is no count of devices a page is
/// meant to meet: at `DeviceSlot::BYTES` a place it holds some thousands,
/// and what bounds the devices that sound at once is the sound helper's
/// render budget, whose ladder stops devices past it (DEC-7888).
const AUDIO_DEVICE_TABLE_BYTES: usize = AUDIO_ARENA / 64;
/// The places of that table.
const AUDIO_DEVICES: usize = AUDIO_DEVICE_TABLE_BYTES / neoteletext_audio::receiver::DeviceSlot::BYTES;
/// What the receiver built from these holds. The sound helper renders
/// every local sound on the mixer's clock, so the port has no capacity of
/// local sounds to refuse past (the engine's DEC-7888: only a port with
/// no clock names one). The decoder lends the receiver a table of
/// [`AUDIO_DEVICES`] further devices as it makes it, and no Opus decoders
/// beyond its own, which `protocol::script::sound::MAX_STREAMS` follows.
const AUDIO_LIMITS: ReceiverLimits = ReceiverLimits {
    store_bytes: AUDIO_ARENA,
    objects: AUDIO_OBJECTS,
    records_in_flight: AUDIO_RECORDS,
    local_capacity: None,
    local_devices: AUDIO_DEVICES,
    opus_decoders: MIN_OPUS_DECODERS,
};
const _: () = assert!(protocol::script::sound::MAX_STREAMS == AUDIO_LIMITS.opus_decoders - 1, "one decoder stays free for stored sounds");
// REQ-AUD-017: a desktop receiver, audio Level B, holds at least that
// level's minimum, which the engine names once (its DEC-2372).
const _: () = assert!(AUDIO_LIMITS.meets(&LEVEL_B_MINIMUM), "the audio receiver is smaller than audio Level B's minimum");

/// A display page as stored: its number, its 25 rows of 7-bit codes, and
/// its title.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exported {
    /// The page number.
    pub page: u16,
    /// Each row's character codes.
    pub rows: Vec<[u8; COLUMNS]>,
    /// The page's title.
    pub title: String,
}

/// A rendered page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rendered {
    /// Red, green and blue of each colour the page uses.
    pub palette: Vec<[u8; 3]>,
    /// The palette index of the screen around the page: its Full Screen
    /// Colour, else its Default Screen Colour (EN 300 706 clause 12.3,
    /// Table 4), as the engine resolved them.
    pub screen: u8,
    /// One palette index per dot, row by row.
    pub indices: Vec<u8>,
    /// The only dots that may differ from the last frame it was drawn over
    /// (the span of each row the engine reports changed, in dots, a
    /// rectangle in each band; TODO-8375): empty when none may, the whole
    /// page when it was drawn over no frame.
    pub damage: protocol::frame::Bands,
    /// The flash phase it was drawn in and the rates its cells flash at,
    /// when the page has flashing cells: it is drawn again only when the
    /// phase of a rate it uses changes.
    pub flash: Option<(FlashPhase, FlashRates)>,
    /// The links found in the page (`hyperlinks.md` section 6).
    #[cfg(feature = "links")]
    pub links: Found,
    /// The page's sub-pages from the one drawn: their count, its place and
    /// its neighbours (the engine's REQ-NAV-005).
    pub subpages: protocol::subpages::SubPageStep,
}

/// The links of a page as the decoder finds them, untrusted.
#[cfg(feature = "links")]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// Page numbers in its text and runs its `LT` lines declare.
    pub candidates: Vec<protocol::links::Candidate>,
    /// Its `LK` lines.
    pub numbers: Vec<protocol::links::NumberLink>,
    /// Its controls, as the engine finds them in its packets X/26
    /// (DOC-1844, the engine's decision E.127).
    pub controls: Vec<protocol::links::Area>,
    /// Its coloured keys and Index, from packet X/27/0, and whether row 24
    /// is shown (`page-controls.md` section 2).
    pub fastext: protocol::links::Fastext,
}

/// The teletext engine for one channel: it reads the channel's bytes,
/// keeps its pages, reports which have arrived or changed, and renders them.
pub struct Engine {
    decoder: Decoder<'static>,
    reader: AutoReader,
    /// Pushed TTI pages and pushed packets, each read in its own form: a
    /// channel may fetch one and push the other (the engine's REQ-WEB-005).
    pushed_pages: AutoReader,
    pushed_packets: AutoReader,
    /// The pages the channel has pushed: a fetched copy of one is older
    /// than what the channel pushed, and is dropped.
    pushed: BTreeSet<u16>,
    /// Each page's count of sub-pages as last told to the trusted core, for
    /// the page list: only those with two or more.
    counts_said: BTreeMap<u16, u16>,
    /// For each magazine, whether its page now arriving in fetched data is
    /// one the channel pushed, whose packets are dropped.
    skipping: [bool; MAGAZINES],
    clock: u64,
    /// The display pages already reported as arrived, each with a digest
    /// of its content, to tell when a new version changes it.
    reported: Vec<Option<u64>>,
    started: Clock,
    /// Pages already reported whose content has since changed.
    updated: Vec<u16>,
    /// Pages already reported whose NAPLPS picture has since been given a
    /// title, or a new one, with that title (TODO-6748).
    retitled: Vec<(u16, String)>,
    /// What the engine's events said changed since it was last asked.
    changes: Changes,
    /// The pages and sub-pages the store has room for.
    store_pages: usize,
    /// Pages and sub-pages whose reception started: when there are as
    /// many as the store has room for, it is full. Only that count is
    /// read, so no more than `store_pages` are kept (security review of 3
    /// December 2026, P10-2): a channel's distinct page and sub-code
    /// pairs, millions of them, once grew it without bound.
    started_pages: BTreeSet<(u16, u16)>,
    /// The full store was reported.
    full_told: bool,
    /// What each fetched page file read since the last take says of its
    /// script: its page, its sub-code, and the name its `JS` line or its
    /// `SCRIPT_REF` record gives, or none for a TTI page with no line.
    script_names: Vec<(u16, u16, Option<String>)>,
    /// The sub-pages, by page and sub-code, whose latest version came in
    /// a TTI page file rather than as packets: the developer console's
    /// Source tab writes them as TTI lines too (REQ-8161 item 3). At most
    /// as many as the store has room for.
    tti_pages: BTreeSet<(u16, u16)>,
    /// What each teletext sub-page a script drew on showed before its
    /// first frame, as its page file gave it, until the page file comes
    /// again: a new page context starts on it (script-api.md section
    /// 12.3; TODO-7902). At most [`script::MAX_PAGE_FILE_LOOKS`].
    page_file_looks: BTreeMap<(u16, u16), Box<script::PageFileLook>>,
    /// The page the audio receiver was last told is open, whose sound
    /// alone starts (the engine's REQ-AUD-012).
    sound_page: Option<u16>,
    /// The channel's log lines read since they were last taken, at most
    /// [`MAX_LOGS_HELD`] (the engine's REQ-INP-026).
    logs: Vec<ChannelLog>,
    /// The retired picture record types the developer console has been
    /// told of, at most the three there are.
    retired_told: Vec<neoteletext_web::records::RetiredPicture>,
    /// Pages whose content was compared to tell whether it changed: the
    /// tests count them.
    #[cfg(test)]
    digests: usize,
    /// The channel's sounds: the audio packets go here, not to the decoder.
    /// On the heap: with the profile's seven instruments, four of each in
    /// its lanes, the receiver is about 270 KB, and an engine moved by
    /// value in an unoptimised build overflowed a test thread's 2 MB
    /// stack.
    audio: Box<storage::AudioReceiver>,
    /// Voice operations waiting to be sent.
    sounds: Vec<Audio>,
    /// The `LT` and `LK` lines of every page file read.
    #[cfg(feature = "links")]
    lines: links::Lines,
    /// The channel's records on its push connection, for its LINKS
    /// records (REQ-1494) and its REGIS records (the engine's REQ-6336).
    records: neoteletext_web::records::RecordReader,
    /// The reader of the picture records of fetched packet files, apart
    /// from the live connection's: a static channel's file with a picture
    /// comes in several messages, its teletext packets first and its record
    /// packets after them in pieces of one message (the browser's
    /// DEC-6817), and a record may lie across two pieces.
    fetched_records: neoteletext_web::records::RecordReader,
    /// The ReGIS and NAPLPS streams the fetched packet file being read
    /// has carried, each its language, page, sub-code and generation,
    /// ended when the file's last piece has been read (TODO-7945). Held to
    /// the sub-pages the two stores keep: one fed before them has been
    /// forgotten there.
    fetched_streams: Vec<(crate::animation::frames::Language, u16, u16, u16)>,
    /// The sub-pages the channel draws in ReGIS (DEC-6335).
    regis: crate::regis::RegisPages,
    /// The sub-pages the channel draws in NAPLPS (DEC-6407).
    naplps: crate::naplps::NaplpsPages,
    /// The row 24 the receiver draws for each page file with `LN` lines,
    /// by page and sub-code (REQ-NAV-011, the engine's E.108). Held to the
    /// sub-pages the store holds (security review of 3 December 2026,
    /// P10-2): see [`Self::bound_receiver_rows`].
    receiver_rows: BTreeMap<(u16, u16), ReceiverRow>,
    /// Which rectangle of each page shown changed since it was last drawn
    /// (the engine's ANIM-4, REQ-6529): only that rectangle is drawn again
    /// over the last frame, and only it is sent (animation.md ANIM-5,
    /// TODO-6563 item 3). A flash phase changes only the cells that look
    /// different in it (the engine's REQ-RND-032). Each tracker keeps the
    /// grid it last saw, so they are kept for the pages shown alone
    /// ([`Engine::keep_trackers`]).
    trackers: RefCell<BTreeMap<u16, DamageTracker>>,
    /// How the pages the user changed are drawn: reveal, hold, mix and a
    /// sub-page (`page-controls.md`, decision 67).
    views: BTreeMap<u16, View>,
    /// Held pages, as they stood when held (the engine's REQ-NAV-006).
    held: BTreeMap<u16, Box<StoredPage>>,
    /// The platform asks for reduced motion (REQ-754, renderer parity
    /// PAR-33): flash shows its characters steadily in the on phase.
    reduced_motion: bool,
    /// The picture sub-pages' sources kept for back and forward (renderer
    /// parity PAR-34).
    pictures: crate::page_cache::PictureSources,
    /// The area of a page under the pointer and whether it is pressed:
    /// drawn in its look (DOC-1947).
    #[cfg(feature = "links")]
    looks: BTreeMap<u16, (protocol::links::Area, bool)>,
    /// The channel's records for its input found since the last call, as
    /// sent, for the trusted core to check (DOC-1951).
    #[cfg(feature = "interaction")]
    input: InputRecords,
    /// Which pushed pages may be drawn, and how old each is (REQ-1558).
    cache: RefCell<PageCache>,
    /// The table of the view's selected page and sub-code, and its
    /// evaluator (page-rules.md RULE-58).
    rules: crate::rules::host::Rules,
    /// What the rule table produced outside the loop's own calls for it,
    /// for the trusted core at the next.
    rule_out: Vec<protocol::decoder::FromDecoder>,
    /// The scripts' local sounds and watched values (script-api.md
    /// section 3.5).
    script_audio: script_locals::ScriptSound,
    /// The presentation clock locked to the interface's frames, and the
    /// paint points (page-rules.md RULE-98, RULE-65).
    lock: crate::frame_lock::FrameLock,
    /// The time a test, or the standalone runner, holds the clock at.
    #[cfg(any(test, feature = "stepped-clock"))]
    fixed_now_us: Option<u64>,
    /// What plays on each audio channel, as the page's rules read it
    /// (RULE-27, RULE-30).
    heard: crate::voice_sink::Heard,
    /// The atomic frames open, the teletext sprites and the animation
    /// state the decoder composes with (animation.md ANIM-22).
    animation: animation::Animated,
}

impl Drop for Engine {
    /// Gives the engine's storage to the next engine made in this thread
    /// (TODO-7448). The decoder left in its place has no store, so making
    /// it allocates nothing.
    fn drop(&mut self) {
        let decoder = core::mem::replace(&mut self.decoder, Decoder::new(&mut [], Config::default()));
        storage::Storage::take_back(decoder, &mut self.audio).give_back();
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    /// An engine with an empty page store of the first size.
    #[must_use]
    pub fn new() -> Self {
        Self::with_store(FIRST_STORE_PAGES)
    }

    /// An engine with an empty page store of `store_pages` pages and
    /// sub-pages, at most [`MAX_STORE_PAGES`].
    #[must_use]
    pub fn with_store(store_pages: usize) -> Self {
        let store_pages = store_pages.clamp(1, MAX_STORE_PAGES);
        // One store for the life of the process, as the engine's sessions
        // do; a bigger one needs a new process (decision 47). An engine
        // dropped gives it to the next made in its thread (TODO-7448).
        let (decoder, audio, devices) = storage::Storage::take(store_pages).lend();
        // Detection decides the format; page files are encoded into
        // packets, so they take the same path as broadcasts.
        let reader = AutoReader::new(AutoConfig { encode_pages: true, ..AutoConfig::default() });
        let pushed_pages = AutoReader::new(AutoConfig { format: Some(Format::Tti), encode_pages: true, ..AutoConfig::default() });
        let pushed_packets = AutoReader::new(AutoConfig { format: Some(Format::T42(T42Variant::Plain)), ..AutoConfig::default() });
        let mut engine = Self {
            decoder,
            reader,
            pushed_pages,
            pushed_packets,
            pushed: BTreeSet::new(),
            counts_said: BTreeMap::new(),
            skipping: [false; MAGAZINES],
            clock: 0,
            reported: vec![None; PAGES],
            started: Clock::now(),
            updated: Vec::new(),
            retitled: Vec::new(),
            changes: Changes::default(),
            store_pages,
            started_pages: BTreeSet::new(),
            full_told: false,
            script_names: Vec::new(),
            tti_pages: BTreeSet::new(),
            page_file_looks: BTreeMap::new(),
            sound_page: None,
            logs: Vec::new(),
            retired_told: Vec::new(),
            #[cfg(test)]
            digests: 0,
            audio,
            sounds: Vec::new(),
            #[cfg(feature = "links")]
            lines: links::Lines::default(),
            records: neoteletext_web::records::RecordReader::new(),
            fetched_records: neoteletext_web::records::RecordReader::new(),
            fetched_streams: Vec::new(),
            regis: crate::regis::RegisPages::default(),
            naplps: crate::naplps::NaplpsPages::default(),
            receiver_rows: BTreeMap::new(),
            trackers: RefCell::new(BTreeMap::new()),
            views: BTreeMap::new(),
            held: BTreeMap::new(),
            reduced_motion: false,
            pictures: crate::page_cache::PictureSources::default(),
            #[cfg(feature = "links")]
            looks: BTreeMap::new(),
            #[cfg(feature = "interaction")]
            input: InputRecords::default(),
            cache: RefCell::new(PageCache::default()),
            rules: crate::rules::host::Rules::default(),
            rule_out: Vec::new(),
            script_audio: script_locals::ScriptSound::default(),
            lock: crate::frame_lock::FrameLock::default(),
            #[cfg(any(test, feature = "stepped-clock"))]
            fixed_now_us: None,
            heard: crate::voice_sink::Heard::default(),
            animation: animation::Animated::default(),
        };
        // A new receiver holds no device, so lending the table tells the
        // sink nothing.
        engine.audio.add_device_table(devices, &mut Outbox::new(&mut engine.sounds, &mut engine.heard));
        engine
    }

    /// The sub-pages the channel draws in ReGIS.
    pub fn regis(&mut self) -> &mut crate::regis::RegisPages {
        &mut self.regis
    }

    /// Marks a page's pictures, in ReGIS and in NAPLPS, as not yet sent:
    /// the page came on screen.
    pub fn show_pictures_again(&mut self, page: u16) {
        self.regis.show_again(page);
        self.naplps.show_again(page);
    }

    /// The sub-pages the channel draws in NAPLPS.
    pub fn naplps(&mut self) -> &mut crate::naplps::NaplpsPages {
        &mut self.naplps
    }

    /// The voice operations produced since the last call, once each.
    pub fn take_sounds(&mut self) -> Vec<Audio> {
        core::mem::take(&mut self.sounds)
    }

    /// The user opened `page`, or none: its sounds play while it is open
    /// (the engine's REQ-AUD-012), and it is the page the engine's decoder
    /// is told is requested, whose latest sub-page its store never evicts
    /// (REQ-328, the engine's REQ-NUM-030) and whose magazine the rolling
    /// header follows (the engine's decision E.11).
    pub fn open_page(&mut self, page: Option<u16>) {
        self.decoder.set_requested(page.and_then(neoteletext_core::types::PageAddress::from_mpp));
        self.sound_page = page;
        self.audio.open_page(page, &mut Outbox::new(&mut self.sounds, &mut self.heard));
    }

    /// Whether the view's sound reaches the viewer, as the trusted core
    /// says (page-rules.md RULE-27): while it does not, the open page's
    /// rules read no audio channel as playing.
    pub fn set_sound_heard(&mut self, heard: bool) {
        self.heard.set_audible(heard);
    }

    /// The time, in milliseconds from any start: a live sound with no new
    /// block for two seconds fades out (the engine's REQ-AUD-014). Called
    /// before each piece of data and at each tick.
    pub fn tick_audio(&mut self, now_ms: u64) {
        self.heard.at(now_ms);
        self.audio.tick(now_ms, &mut Outbox::new(&mut self.sounds, &mut self.heard));
    }

    /// The channel's records for its input found since the last call, once
    /// each.
    #[cfg(feature = "interaction")]
    pub fn take_input(&mut self) -> InputRecords {
        core::mem::take(&mut self.input)
    }

    /// The pages whose packets arrived, or whose reception started, ended
    /// or was erased, since the last call; and whether data every page may
    /// use changed (a magazine's or an enhancement page's), when every
    /// shown page is to be drawn again.
    pub fn take_changed(&mut self) -> Changed {
        let (started, changed) = self.changes.take_changed();
        for key in started {
            if self.started_pages.len() >= self.store_pages {
                break;
            }
            self.started_pages.insert(key);
        }
        changed
    }

    /// The channel's log lines read since the last call, with each start
    /// of a sound refused for its length that no script is told of, then
    /// a warning for each NAPLPS sub-page whose drawing met one of its renderer's
    /// work bounds since (DEC-6851): the page stops drawing, and the
    /// developer console says why.
    pub fn take_logs(&mut self) -> Vec<ChannelLog> {
        self.tell_refused_starts();
        let mut logs = core::mem::take(&mut self.logs);
        logs.extend(self.naplps.take_notes().into_iter().map(|note| ChannelLog {
            level: interface_core::console::Level::Warning,
            page: Some(note.page),
            text: format!("{:03X}/{:04X}: {}", note.page, note.sub, note.text),
        }));
        logs
    }

    /// True once, when as many pages and sub-pages have been received as
    /// the store has room for: the oldest are being forgotten, and the
    /// decoder should be started again with more room.
    pub fn take_store_full(&mut self) -> bool {
        if self.full_told || self.started_pages.len() < self.store_pages {
            return false;
        }
        self.full_told = true;
        true
    }

    /// Microseconds on the presentation clock, which every tick, flash and
    /// animation step is counted on and sounds are kept by: the engine's
    /// own clock as [`crate::frame_lock::FrameLock`] moves it toward the
    /// interface's frames (page-rules.md RULE-98).
    #[must_use]
    pub fn now_us(&self) -> u64 {
        self.lock.presentation_us(self.real_us())
    }

    /// Microseconds since the engine started, unmoved.
    #[must_use]
    pub fn real_us(&self) -> u64 {
        #[cfg(any(test, feature = "stepped-clock"))]
        if let Some(now) = self.fixed_now_us {
            return now;
        }
        u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    /// The timed test's own setting (page-rules.md RULE-66): the tick left
    /// unlocked, with the paint points at the ticks.
    pub fn leave_unlocked(&mut self) {
        self.lock = crate::frame_lock::FrameLock::unlocked();
    }

    /// RULE-98 item 3: moves the presentation clock toward the interface's
    /// frames before the loop waits for the next tick, once a tick.
    pub fn slew_clock(&mut self) {
        let real = self.real_us();
        self.lock.slew(real);
    }

    /// RULE-65: whether the decoder may paint now, at a paint point or,
    /// with no `FramePhase` in force, at once.
    #[must_use]
    pub fn paint_due(&self) -> bool {
        self.lock.paint_due(self.real_us())
    }

    /// The next paint point on the presentation clock, which a repaint
    /// owed waits for; `None` with no `FramePhase` in force.
    #[must_use]
    pub fn next_paint_us(&self) -> Option<u64> {
        self.lock.next_paint_us(self.real_us())
    }

    /// The paint point at or before now on the engine's own clock, for the
    /// timed test's hops (page-rules.md RULE-66).
    #[cfg(feature = "timed-test")]
    #[must_use]
    pub fn paint_point_real_us(&self) -> Option<u64> {
        self.lock.paint_point_at_or_before(self.real_us())
    }

    /// The loop woke `late_us` after a deadline it waited for (RULE-98
    /// item 5): the paint points are aimed that much earlier.
    pub fn woke_late(&mut self, late_us: u64) {
        self.lock.woke_late(late_us);
    }

    /// The decoder painted, from `began_real_us` on the engine's own clock
    /// to now: its paint point is spent, and a frame finished after its
    /// composition is counted (RULE-98 item 5).
    pub fn painted(&mut self, began_real_us: u64) {
        let finished = self.real_us();
        self.lock.painted(began_real_us, finished);
    }

    /// Holds the engine's clock at `now_us`, for a test that scripts time
    /// and for the standalone runner, whose clock is stepped and never
    /// read (script-api.md section 16).
    #[cfg(any(test, feature = "stepped-clock"))]
    pub fn set_now_us(&mut self, now_us: u64) {
        self.fixed_now_us = Some(now_us);
    }

    /// When the audio receiver next needs [`Engine::tick_audio`], in
    /// milliseconds on [`Engine::now_us`]'s clock: `None` while no live
    /// sound plays (the engine's decision E.98).
    #[must_use]
    pub fn next_audio_tick_ms(&self) -> Option<u64> {
        self.audio.next_tick_ms()
    }

    /// What the channel's audio receiver holds, as it reports it, for the
    /// browser to publish (the engine's REQ-AUD-017).
    #[must_use]
    pub fn audio_limits(&self) -> ReceiverLimits {
        self.audio.limits()
    }

    /// The pages whose content changed since they were reported, once each.
    pub fn take_updated(&mut self) -> Vec<u16> {
        core::mem::take(&mut self.updated)
    }

    /// The pages already reported as arrived whose NAPLPS picture was
    /// given a title since, or a new one, each with its latest title
    /// (DEC-6638 item 3, TODO-6748): a page reported later arrives with
    /// its title, so it is not here.
    pub fn take_retitled(&mut self) -> Vec<(u16, String)> {
        core::mem::take(&mut self.retitled)
    }

    /// Notes a page's NAPLPS title if it is not `before`, what it was
    /// before a record was applied, and the page has been reported.
    fn note_title(&mut self, page: u16, before: Option<&str>) {
        let Some(title) = self.naplps.title(page).filter(|title| Some(*title) != before) else { return };
        let reported = interface_core::channel::page_index(page).and_then(|index| self.reported.get(index)).is_some_and(Option::is_some);
        if reported {
            let title = String::from(title);
            self.retitled.retain(|(held, _)| *held != page);
            self.retitled.push((page, title));
        }
    }
}
