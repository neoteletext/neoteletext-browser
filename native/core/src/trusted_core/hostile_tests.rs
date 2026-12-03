//! Requirement 3.9's hostile interface harness: the trusted core, as
//! built, against an interface that sends every kind of message with
//! arbitrary values, malformed and replayed, as fast as it can. Messages
//! are made at the byte level and read by the protocol's own reader, as
//! the core reads the interface's pipe, so whatever the reader lets
//! through is what the core must stand against. After each one the harness
//! checks that a page intent moved a tab, in any window, only to a link the
//! core holds in its own table, and changed no setting or bookmark
//! (REQ-685), and that a page intent that moved no tab asked to start no
//! helper and handed no page to the web browser; at the end, that nothing sent to the interface carried
//! any part of a viewer key (requirement 3.6, VS-116), that the core never panicked, and that it
//! acted on most of what its reader took, rather than ignoring it as for
//! a window not open, so that the checks saw the core at work. It runs
//! with bookmarks, the start page, file channels, and a second, private
//! window (finding F-98).
//!
//! On macOS and Linux the core runs against a stand-in for the broker
//! (`confine::broker::stand_in`, a test's feature only), as it does when
//! the browser runs, and each event is followed by the core's timed work
//! and its flush, as in its event loop. The stand-in keeps every request
//! and everything the core writes to each helper, so the harness also
//! checks, after every intent, that a page intent that moved no tab asked
//! the broker for nothing (no helper, no file, no hand-off); that no intent started a
//! helper outside the browser's roles or with arguments the core does not
//! give (an interface or sound helper, a decoder's store outside its
//! bounds, a fetcher for a channel no tab holds, the local network not
//! asked for); that only a confirmation in the strip handed an address to
//! the web browser; and that every decoder and fetcher the core holds is
//! for a tab's channel. At the end it reads what the core sent each
//! helper with the helper's own reader: every message must be one the
//! helper accepts (no page or sub-page outside a decoder's store), and no
//! decoder may be given another channel's bytes, a private tab's among
//! them.
//!
//! `real_helpers` runs the rounds again with the real decoder and fetcher,
//! confined, against two reference channels on this computer that log every
//! request, and compares what each channel heard with a quiet run's.
//!
//! `helpers` turns the harness round: the core against hostile helpers, a
//! decoder, a fetcher, the sound helper and the phone keyboard, whose
//! messages must never end it (finding P13-2 of the review of 3 December
//! 2026).
//!
//! The interface's process is not replaced here: the broker starts it, and
//! a way to start another would be a way into a release build. The core is
//! the same code either way; its pipe is the only difference.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]

use std::io::Write;
use std::sync::mpsc;

// The core against hostile helpers rather than a hostile interface
// (finding P13-2 of the review of 3 December 2026, TODO-7603).
#[cfg(unix)]
mod helpers;
#[cfg(unix)]
mod real_helpers;
// The reference channel and its programs' build, shared with the tests in
// `core/tests` that run it.
#[cfg(unix)]
#[allow(clippy::arithmetic_side_effects, reason = "a test's deadlines, as in the tests it is shared with")]
#[path = "../../tests/reference_channel/site.rs"]
mod reference_channel;
#[cfg(unix)]
mod watch;
#[cfg(unix)]
use watch::{Watch, check_helpers};

use interface_core::canvas::PageKey;
use interface_core::controls::{FastextKey, PageControl};
use protocol::fetcher::FromFetcher;
use protocol::{ToCore, read_from_core, read_from_interface, write_to_core};

use super::Core;
use crate::session::Session;
use neoteletext::bookmarks::Bookmarks;
use neoteletext::outbox::Outbox;
use neoteletext::settings::Settings;

/// The bookmark on the start page the rounds may open.
const BOOKMARK: &str = "https://weather.invalid/teletext/";
/// The link to another channel in the core's table.
#[cfg(feature = "links")]
const LINKED: &str = "https://linked.invalid/teletext/";
/// Where a page intent may take a tab: what the core holds, never anything
/// an intent names (REQ-685).
#[cfg(feature = "links")]
const FOLLOWABLE: [&str; 2] = [BOOKMARK, LINKED];
#[cfg(not(feature = "links"))]
const FOLLOWABLE: [&str; 0] = [];
/// Messages sent in a run: enough to reach every kind many times with
/// many values, quick enough for the commit gate.
const ROUNDS: usize = 30_000;
/// The kinds an interface may send are numbered from 16 to 73; a few below
/// and above are sent too, which the reader must refuse.
const KINDS: u8 = 80;
/// The longest made payload: most kinds' bounds, and past several.
const MAX_MADE: usize = 96;
/// Payloads tried for each kind and length while learning which lengths a
/// kind takes.
const TRIES: usize = 12;
/// The mask that makes a byte small: 0 to 3.
const SMALL: u8 = 3;
/// One round in this many names a window that is open, as a real
/// interface does before a message for a window other than the last one
/// named. Without them the first `From` that names no open window, which
/// the rounds make often, leaves the core ignoring every later intent but
/// a window's (`from_closed`), and the rounds reached little but the
/// reader: in the build with no optional feature, on 24 October 2026, the
/// core acted on 788 of the 12,412 intents taken, all but 69 of them a
/// `From`. One in 16 has the core act on most intents in every feature
/// shape.
const OPEN_WINDOW_EVERY: usize = 16;
/// The core must act on more than this fraction's share, one in two, of
/// the intents the reader takes. Measured on 24 October 2026 in the six
/// feature shapes the gates build (default, none, links, interaction,
/// phone-keyboard, links with interaction), with the harness's seed and
/// three to five others each: 77 % to 86 %; without the rounds that name
/// an open window, 6 %.
const REACHED_FLOOR_DIVISOR: usize = 2;
/// The least the rounds must have the broker do, in helpers started,
/// decoders whose input was checked and messages read by the helpers' own
/// readers: one for every hundred rounds. The least measured in those runs
/// was 2,262 helpers started, 1,559 decoders and 1,727 messages, five
/// times this or more; before the rounds named open windows, the build
/// with no optional feature reached 31, 24 and 29 to 33.
#[cfg(unix)]
const BROKER_FLOOR: usize = ROUNDS / 100;

struct Sink(mpsc::Sender<Vec<u8>>);

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let _ = self.0.send(bytes.to_vec());
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A small deterministic random source, xorshift64*, so that a run that
/// fails is repeated by its seed.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, limit: usize) -> usize {
        self.next().checked_rem(u64::try_from(limit).unwrap_or(u64::MAX)).and_then(|value| usize::try_from(value).ok()).unwrap_or(0)
    }

    fn byte(&mut self) -> u8 {
        self.next().to_be_bytes()[0]
    }
}

/// A payload of `length` random bytes: half the time small numbers, which
/// reach real tabs, rows, pages and short strings more often than chance.
fn payload(random: &mut Random, length: usize) -> Vec<u8> {
    let small = random.below(2) == 0;
    (0..length).map(|_| if small { random.byte() & SMALL } else { random.byte() }).collect()
}

fn framed(kind: u8, told: usize, payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![kind];
    bytes.extend_from_slice(&u32::try_from(told).unwrap_or(u32::MAX).to_be_bytes());
    bytes.extend_from_slice(payload);
    bytes
}

fn accepted(bytes: &[u8]) -> bool {
    let mut input = bytes;
    matches!(read_from_interface(&mut input), Ok(Some(_)))
}

/// The kinds and lengths the reader accepts, found by trying each: the
/// harness learns the protocol from its reader rather than from a copy of
/// it that could drift.
fn shapes(random: &mut Random) -> Vec<(u8, usize)> {
    let mut found = Vec::new();
    for kind in 0..KINDS {
        for length in 0..MAX_MADE {
            if (0..TRIES).any(|_| accepted(&framed(kind, length, &payload(random, length)))) {
                found.push((kind, length));
            }
        }
    }
    found
}

/// Messages a real interface sends, encoded, to be replayed and mutated;
/// `start_page` is a bookmark page of the start page's tab, and `private`
/// the private window.
fn samples(start_page: PageKey, private: u32) -> Vec<Vec<u8>> {
    #[cfg_attr(not(feature = "links"), expect(unused_mut, reason = "only the links samples are added to it"))]
    let mut messages = vec![
        ToCore::NewTab,
        ToCore::SelectTab(1),
        ToCore::CloseTab(0),
        ToCore::MoveTab { from: 0, to: 1 },
        ToCore::Navigate("https://other.invalid/teletext/#p200".into()),
        ToCore::Back,
        ToCore::Forward,
        ToCore::Reload,
        ToCore::Home,
        ToCore::Bookmark,
        ToCore::Console(true),
        ToCore::Suggest("news".into()),
        ToCore::TabList(false),
        ToCore::GoTo { forward: false, steps: 1 },
        ToCore::NewPrivateTab,
        ToCore::PageControl(PageControl::Fastext(FastextKey::Red)),
        ToCore::PageControl(PageControl::Reveal),
        ToCore::PageControl(PageControl::SubPage(true)),
        // A page of the standard's 8,190 sub-pages (decision 119): its
        // last sub-page chosen, and its last rows asked for.
        ToCore::PageControl(PageControl::SubPageOf { channel: start_page.channel, page: 0x210, subcode: 0x3F7E }),
        ToCore::SubPageRows { channel: start_page.channel, page: 0x210, range: protocol::subpages::SubPageRange { first: 8_126, count: 64 }, request: 0xFFFF },
        ToCore::Opened(Some(start_page)),
        ToCore::TabToWindow { tab: 0, window: private, index: 0 },
        ToCore::From(private),
        // The filmstrip's tabs in view (REQ-687's fifth exception): a tab,
        // the private window's number and no tab's.
        ToCore::Thumbnails(vec![start_page.channel, private, u32::MAX]),
    ];
    #[cfg(feature = "links")]
    messages.extend([ToCore::Point(None), ToCore::Typed { number: 0x200, opened: None }, ToCore::Confirm(1), ToCore::Cancel(1)]);
    messages.iter().map(encoded).collect()
}

/// A message as the interface's pipe carries it.
fn encoded(message: &ToCore) -> Vec<u8> {
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, message).unwrap();
    bytes
}

/// One frame as the interface's pipe carries it: a learnt shape with new
/// contents, a real message with a byte changed or another kind, or bytes
/// at random, sometimes with a length that lies.
fn frame(random: &mut Random, shapes: &[(u8, usize)], samples: &[Vec<u8>]) -> Vec<u8> {
    match random.below(5) {
        // A real message as it is, as a compromised interface would send.
        4 => samples[random.below(samples.len())].clone(),
        0 | 1 => {
            let (kind, length) = shapes[random.below(shapes.len())];
            framed(kind, length, &payload(random, length))
        }
        2 => {
            let mut bytes = samples[random.below(samples.len())].clone();
            let at = random.below(bytes.len());
            match random.below(3) {
                0 => bytes[0] = u8::try_from(random.below(usize::from(KINDS))).unwrap_or(0),
                1 => bytes[at] = random.byte(),
                _ => bytes[at] ^= 1 << random.below(8),
            }
            bytes
        }
        _ => {
            let kind = u8::try_from(random.below(usize::from(KINDS))).unwrap_or(0);
            let length = random.below(MAX_MADE);
            let told = if random.below(4) == 0 { length.saturating_add(random.below(8)) } else { length };
            framed(kind, told, &payload(random, length))
        }
    }
}

/// The intents a page, not the user in the strip, can make: they may take
/// a tab to another channel only by a link the core holds (REQ-685).
fn is_page_intent(intent: &ToCore) -> bool {
    match intent {
        ToCore::Visible(_) | ToCore::Cell { .. } | ToCore::Opened(_) | ToCore::Window(_) => true,
        #[cfg(feature = "links")]
        ToCore::Point(_) | ToCore::Typed { .. } | ToCore::Focused(_) => true,
        #[cfg(feature = "interaction")]
        ToCore::Input(_) | ToCore::Editing(_) | ToCore::WallWithoutPage => true,
        _ => false,
    }
}

/// A confirmation in the strip: the one intent that may hand an address to
/// the web browser (REQ-808).
fn is_confirmation(intent: &ToCore) -> bool {
    #[cfg(feature = "links")]
    return matches!(intent, ToCore::Confirm(_));
    #[cfg(not(feature = "links"))]
    {
        let _ = intent;
        false
    }
}

/// Each tab's channel in every window, as the strip names it, with
/// whether it is private.
fn channels(session: &Session) -> Vec<(String, bool)> {
    session.all_tabs().map(|tab| (tab.address().map(|address| address.channel_text().to_owned()).unwrap_or_default(), tab.private)).collect()
}

/// The channels in `after` that no tab held in `before`.
fn moved_to(before: &[(String, bool)], after: &[(String, bool)]) -> Vec<String> {
    after.iter().filter(|channel| !before.contains(channel)).map(|(address, _)| address.clone()).collect()
}

/// On Windows the core has no stand-in broker (it passes pipes the
/// Windows way, which `confine` has no stand-in of): nothing is watched,
/// and a page intent's asking is caught by [`NO_BROKER`] alone.
#[cfg(not(unix))]
struct Watch;

#[cfg(not(unix))]
#[allow(clippy::unused_self, reason = "the same calls as the stand-in's watch, which does something with each")]
impl Watch {
    fn start() -> (Option<std::sync::Arc<confine::broker::Broker>>, Self) {
        (None, Self)
    }
    fn take(&mut self) {}
    fn check_intent(&mut self, _: &Core, _: bool, _: bool, _: &str) {}
    fn check_timed(&mut self, _: &Core, _: &str) {}
    fn note_channels(&mut self, _: &Core, _: u64) {}
}

#[cfg(not(unix))]
fn check_helpers(_: &Core, _: &str) {}

/// What this core without a broker answers when asked to start a helper
/// or hand a page to the web browser: a page intent that moves no tab must
/// never ask.
const NO_BROKER: &str = "no broker: this trusted core starts nothing";

/// The [`ROUNDS`] of messages made at random, each read as the core reads
/// the interface's pipe and acted on, checked after each; how many the
/// reader took, how many it refused, and how many of those it took the
/// core acted on, rather than ignored as for a window not open.
#[allow(clippy::arithmetic_side_effects, reason = "a test's counts")]
fn hostile_rounds(core: &mut Core, watch: &mut Watch, start_page: PageKey, private: u32) -> (usize, usize, usize) {
    let mut random = Random(0x5EED_0309_2026);
    let shapes = shapes(&mut random);
    let samples = samples(start_page, private);
    assert!(shapes.len() > 30, "the reader accepted only {} shapes", shapes.len());
    let (mut taken, mut refused, mut reached) = (0_usize, 0_usize, 0_usize);
    for round in 0..ROUNDS {
        let bytes = if random.below(OPEN_WINDOW_EVERY) == 0 {
            let windows = core.session.window_ids();
            encoded(&ToCore::From(windows[random.below(windows.len())]))
        } else {
            frame(&mut random, &shapes, &samples)
        };
        let mut input = bytes.as_slice();
        // A malformed message ends the interface's reader, and the browser
        // with it (requirement 4.3): refused, not acted on.
        let Ok(Some(intent)) = read_from_interface(&mut input) else {
            refused += 1;
            continue;
        };
        taken += 1;
        // While the window named is not open, only a `From` is acted on.
        if !core.from_closed || matches!(intent, ToCore::From(_)) {
            reached += 1;
        }
        let page_intent = is_page_intent(&intent);
        let confirmation = is_confirmation(&intent);
        let described = format!("round {round}: {intent:?}");
        let before = (channels(&core.session), core.settings.clone(), core.session.bookmarks.text());
        let generation = core.generation;
        // An error is the browser ending, as for a write that failed; a
        // panic is the fault the harness is for.
        let result = core.intent(intent);
        let moved = moved_to(&before.0, &channels(&core.session));
        if page_intent && moved.is_empty() {
            assert_ne!(result, Err(String::from(NO_BROKER)), "a page intent asked to start a helper or hand a page on: {described}");
        }
        watch.check_intent(core, page_intent && moved.is_empty(), confirmation, &described);
        // The event loop's timed work and flush follow every event.
        if matches!(result, Ok(true)) {
            let _ = core.tick().and_then(|()| core.flush());
            watch.check_timed(core, &described);
        }
        watch.note_channels(core, generation);
        if !matches!(result, Ok(true)) {
            // The last tab closed: the browser would end, and its helpers
            // with it (`run`'s `shut_down`). Open another and go on, as a
            // new start would: the window sent whole, which ends the last
            // run's helpers and starts the new tab's.
            if core.session.tabs.is_empty() {
                core.session.open("https://news.invalid/teletext/").unwrap();
                let described = format!("{described}, then a new start");
                let generation = core.generation;
                match core.send_window_whole() {
                    Ok(()) => {}
                    // Without the stand-in broker, as on Windows, the new
                    // tab's helpers cannot be started.
                    Err(error) if cfg!(not(unix)) && error == NO_BROKER => {}
                    Err(error) => panic!("{described}: {error}"),
                }
                watch.check_timed(core, &described);
                watch.note_channels(core, generation);
                check_helpers(core, &described);
            }
            continue;
        }
        if page_intent {
            assert!(
                moved.iter().all(|address| FOLLOWABLE.contains(&address.as_str())),
                "a page intent moved a tab to {moved:?}, no link the core holds: {described}"
            );
            assert_eq!(
                (core.settings.clone(), core.session.bookmarks.text()),
                (before.1, before.2),
                "a page intent changed a setting or the bookmarks: {described}"
            );
        }
        check_helpers(core, &described);
    }
    (taken, refused, reached)
}

/// Every message the core sent the interface, once the core has gone,
/// checked for the viewer key's public half, the one part the core shows
/// anyone, and only to its channel (VS-116); how many there were.
#[allow(clippy::arithmetic_side_effects, reason = "a test's counts")]
fn sent_without_the_key(written: &mpsc::Receiver<Vec<u8>>, public_key: &[u8]) -> usize {
    let mut bytes = Vec::new();
    // The writing thread ends once all is written, and its sink with it.
    while let Ok(chunk) = written.recv() {
        bytes.extend(chunk);
    }
    let mut output = bytes.as_slice();
    let mut messages = 0_usize;
    while let Ok(Some(message)) = read_from_core(&mut output) {
        messages += 1;
        let _ = message;
    }
    assert!(!bytes.windows(public_key.len()).any(|window| window == public_key), "a viewer key in the bytes sent");
    messages
}

/// The file channels the harness opens: the stand-in broker reads any
/// path, and marks its page with the path (`watch`). A file address is an
/// absolute path, which on Windows begins with a drive: there,
/// "/hostile-harness/..." is read as a host name.
#[cfg(not(windows))]
const FILE_CHANNEL: &str = "/hostile-harness/news.tti";
#[cfg(not(windows))]
const PRIVATE_FILE_CHANNEL: &str = "/hostile-harness/private.tti";
#[cfg(windows)]
const FILE_CHANNEL: &str = r"C:\hostile-harness\news.tti";
#[cfg(windows)]
const PRIVATE_FILE_CHANNEL: &str = r"C:\hostile-harness\private.tti";

/// Finding F-98's hand-off, before the rounds: a web link's question in
/// the strip is not answered by page intents, and, confirmed, hands its
/// address on through the broker once, as the stand-in sees; so the
/// rounds' check that nothing else does is one that would see it.
#[cfg(all(unix, feature = "links"))]
fn a_confirmed_web_link_is_handed_on(core: &mut Core, watch: &mut Watch) {
    use neoteletext::links::{Channel, DWELL_MILLISECONDS, Follow, PROMPT_DELAY_MILLISECONDS};
    use protocol::links::{Candidate, Fastext, Spot};
    const WEB: &str = "https://www.example.invalid/";
    let tab = core.session.active_tab().unwrap();
    let (channel, address) = (tab.channel.id, tab.address().unwrap().clone());
    let key = PageKey { channel, page: 0x100 };
    let web = Candidate { row: 5, column: 0, length: 7, double: false, light: false, target: format!("web:{WEB}") };
    core.links.opened(Some(key));
    core.links.found(key, vec![web], Vec::new(), Vec::new(), Fastext::default());
    core.links.image(key, 1, &Channel { id: channel, address: &address }, 0);
    let spot = Spot { key, version: 1, column: 1, row: 5 };
    core.links.point(Some(spot));
    let Ok(Follow::Ask(prompt)) = core.links.click(spot, Some(channel), DWELL_MILLISECONDS) else { panic!("a web link asks first") };
    // Past the question's half second, measured from the core's start.
    std::thread::sleep(std::time::Duration::from_millis(PROMPT_DELAY_MILLISECONDS + DWELL_MILLISECONDS + 100));
    watch.take();
    // Page intents while the question stands hand nothing on.
    for intent in [ToCore::Point(Some(spot)), ToCore::Visible(vec![key]), ToCore::Point(None)] {
        let described = format!("{intent:?}, with a web link's question in the strip");
        assert_eq!(core.intent(intent), Ok(true));
        watch.check_intent(core, true, false, &described);
    }
    assert_eq!(core.intent(ToCore::Confirm(prompt.id)), Ok(true));
    let handed: Vec<_> = watch.take().into_iter().filter(|request| matches!(request, confine::broker::Request::OpenWeb(_))).collect();
    assert_eq!(handed, [confine::broker::Request::OpenWeb(WEB.into())], "the confirmed link, handed on once");
}

/// A link to another channel in the core's table is followed by a cell
/// intent alone, with no question (REQ-1670); so the rounds' check that a
/// page intent reaches nothing else is one that would see it (REQ-685).
#[cfg(all(unix, feature = "links"))]
fn a_held_link_is_followed_by_a_cell_intent(core: &mut Core, watch: &mut Watch) {
    use neoteletext::links::{Channel, DWELL_MILLISECONDS};
    use protocol::links::{Candidate, Fastext, Spot};
    let tab = core.session.active_tab().unwrap();
    let (channel, address, from) = (tab.channel.id, tab.address().unwrap().clone(), channels(&core.session));
    let key = PageKey { channel, page: 0x100 };
    let linked = Candidate { row: 5, column: 0, length: 7, double: false, light: false, target: LINKED.into() };
    core.links.opened(Some(key));
    core.links.found(key, vec![linked], Vec::new(), Vec::new(), Fastext::default());
    core.links.image(key, 2, &Channel { id: channel, address: &address }, 0);
    let spot = Spot { key, version: 2, column: 1, row: 5 };
    std::thread::sleep(std::time::Duration::from_millis(DWELL_MILLISECONDS + 100));
    watch.take();
    // Where no link lies, a cell intent moves nothing.
    assert_eq!(core.intent(ToCore::Cell { key, version: 2, column: 30, row: 20 }), Ok(true));
    assert_eq!(channels(&core.session), from, "a cell with no link in the table");
    let generation = core.generation;
    assert_eq!(core.intent(ToCore::Point(Some(spot))), Ok(true));
    assert_eq!(core.intent(ToCore::Cell { key, version: 2, column: spot.column, row: spot.row }), Ok(true));
    assert_eq!(moved_to(&from, &channels(&core.session)), [LINKED], "the held link, at once");
    watch.check_intent(core, false, false, "a cell on a held link");
    watch.note_channels(core, generation);
    assert_eq!(core.intent(ToCore::Back), Ok(true));
    watch.take();
}

#[test]
#[allow(clippy::arithmetic_side_effects, reason = "a test's counts")]
fn the_core_stands_against_a_hostile_interface() {
    // The broker raises the limit on open files the core inherits; here the
    // core, the stand-in and its helpers' ends of their pipes are all in this
    // one process, which macOS starts with room for 256.
    #[cfg(unix)]
    confine::raise_descriptor_limit().unwrap();
    let folder = std::env::temp_dir().join(format!("neoteletext-hostile-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let (sender, written) = mpsc::channel();
    let (events, _incoming) = mpsc::channel();
    let (broker, mut watch) = Watch::start();
    // File channels are read through the broker, as `run` has them read.
    let session = match &broker {
        Some(broker) => {
            let reader = std::sync::Arc::clone(broker);
            Session::with_reader(Bookmarks::default(), Box::new(move |path: &std::path::Path| reader.read_source(path).map(crate::source::Source::from_bytes)))
        }
        None => Session::new(Bookmarks::default()),
    };
    let mut core = Core::new(session, None, (Settings::default(), Some(folder.clone())), events, Outbox::new(Sink(sender)), broker);
    // Bookmarks, and the start page that lists them, with its bookmark
    // pages, the addresses a page intent may open (REQ-1670).
    core.session.bookmarks.add(neoteletext::bookmarks::BAR, "Weather", BOOKMARK).unwrap();
    core.session.open("https://news.invalid/teletext/").unwrap();
    core.session.open("https://sport.invalid/teletext/").unwrap();
    core.session.open(FILE_CHANNEL).unwrap();
    core.session.open(neoteletext::address::START_PAGE).unwrap();
    let start_page = PageKey { channel: core.session.tabs[3].channel.id, page: 0x201 };
    // A second window, private, whose tab a page intent must not move or
    // reach (findings F-65, F-83, F-84, F-98), with a file channel whose
    // bytes no other channel's decoder may be given.
    let first = core.session.window;
    let private = core.session.new_window(true).unwrap();
    core.session.open_private("https://secret.invalid/teletext/").unwrap();
    core.session.open_private(PRIVATE_FILE_CHANNEL).unwrap();
    core.switch_window(first);
    // A viewer key for the first channel, which the interface must never
    // see any part of (VS-116).
    let channel = core.session.tabs[0].channel.id;
    core.viewer_gesture(channel);
    let challenged = FromFetcher::StateChallenged { request: 1, challenge: [0x3C; 32], create: true };
    let Some(protocol::fetcher::ToFetcher::StateAnswer { reply: protocol::fetcher::StateReply::Proof { public_key, .. }, .. }) =
        core.state_reply(channel, &challenged).unwrap()
    else {
        panic!("the channel was given a key")
    };
    // Pages on screen, so that cells, links and frames have somewhere to be.
    let page = PageKey { channel, page: 0x100 };
    core.intent(ToCore::Visible(vec![page])).unwrap();
    #[cfg(all(unix, feature = "links"))]
    {
        a_confirmed_web_link_is_handed_on(&mut core, &mut watch);
        a_held_link_is_followed_by_a_cell_intent(&mut core, &mut watch);
    }

    // First the real message a compromised interface would send at once:
    // a tab moved into the private window.
    watch.take();
    let intent = ToCore::TabToWindow { tab: 0, window: private, index: 0 };
    let page_intent = is_page_intent(&intent);
    let described = format!("{intent:?}");
    let before = (channels(&core.session), core.session.bookmarks.text());
    let result = core.intent(intent);
    assert_ne!(result, Err(String::from(NO_BROKER)), "{described} asked to start a helper or hand a page on");
    watch.check_intent(&core, page_intent, false, &described);
    assert_eq!((channels(&core.session), core.session.bookmarks.text()), before, "{described} moved a tab");
    // Every channel's helpers, started as a tab is chosen, as the user
    // would; what they are told is checked at the end. Without the
    // stand-in broker, as on Windows, nothing can start them. What they
    // asked of the broker is checked here, as theirs: left for the first
    // round to take, it was laid to that round's intent.
    #[cfg(unix)]
    {
        let generation = core.generation;
        let described = "SelectTab(2), before the rounds";
        core.intent(ToCore::SelectTab(2)).unwrap();
        watch.check_intent(&core, false, false, described);
        core.tick().and_then(|()| core.flush()).unwrap();
        watch.check_timed(&core, described);
        watch.note_channels(&core, generation);
    }

    let (taken, refused, reached) = hostile_rounds(&mut core, &mut watch, start_page, private);
    core.to_interface.flush().unwrap();
    drop(core);
    let messages = sent_without_the_key(&written, &public_key);
    // The harness reached the core often, not only the reader: the core
    // acted on most of what the reader took.
    assert!(
        taken > ROUNDS / 5 && refused > 0 && messages > 0 && reached > taken / REACHED_FLOOR_DIVISOR,
        "accepted {taken}, refused {refused}, acted on {reached}, sent {messages}"
    );
    #[cfg(unix)]
    {
        // The broker was reached: helpers started, files read, and what the
        // helpers were sent, read by their own readers, with a file
        // channel's decoder given its own file.
        let (starts, reads) = (watch.starts, watch.reads);
        let to_helpers = watch.finish();
        assert!(
            starts > BROKER_FLOOR && reads > 0 && to_helpers.decoders > BROKER_FLOOR && to_helpers.own_files > 0 && to_helpers.messages > BROKER_FLOOR,
            "started {starts}, read {reads}, sent {to_helpers:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&folder);
}

/// REQ-INT-127 (decision 125): a hostile interface's move, wheel or contact
/// whose dot lies outside its cell, or outside the 480 by 500 page image,
/// is refused by the trusted core's reader of the interface's pipe, which
/// closes the interface; the same intent with its dot inside its cell is
/// read. On the code before, every such dot was taken.
#[cfg(feature = "interaction")]
#[test]
fn a_dot_outside_its_cell_is_refused_from_the_interface() {
    use neoteletext_input::event::{MouseAction, Point};
    use protocol::interaction::{InputIntent, Intent, TouchPhase};
    /// The last bytes of a position on the pipe: its dot, across then down,
    /// and its modifiers.
    const DOT_AND_MODS: usize = 4 + 4 + 1;
    let at = Point { column: 10, row: 5, pixels: Some((125, 110)), mods: 0 };
    let key = PageKey { channel: 1, page: 0x100 };
    for intent in [
        Intent::Mouse { action: MouseAction::Move, button: 0, at },
        Intent::Wheel { dx: 0, dy: 120, at },
        Intent::Touch { phase: TouchPhase::Began, contact: 3, at },
    ] {
        let good = encoded(&ToCore::Input(InputIntent { key, intent }));
        assert!(matches!(read_from_interface(&mut good.as_slice()), Ok(Some(ToCore::Input(_)))));
        let across = good.len().checked_sub(DOT_AND_MODS).unwrap();
        let down = across.checked_add(4).unwrap();
        let end = down.checked_add(4).unwrap();
        for (x, y) in [(132_u32, 110_u32), (125, 120), (480, 110), (125, 500), (u32::MAX, 0)] {
            let mut bad = good.clone();
            bad[across..down].copy_from_slice(&x.to_be_bytes());
            bad[down..end].copy_from_slice(&y.to_be_bytes());
            assert!(read_from_interface(&mut bad.as_slice()).is_err(), "the dot ({x}, {y}) in cell (10, 5)");
        }
    }
}
