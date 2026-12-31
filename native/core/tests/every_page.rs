//! The real browser over every page of every channel, headless (REQ-8058
//! part 3). The browser built as the release builds it is started under a
//! private headless Wayland compositor and each page of each channel in a
//! folder of channels is watched: its window captured, and everything the
//! browser's processes write read. Two passes, as two tests, because they
//! catch different faults:
//!
//! - **Opened** ([`every_page_opens_in_a_fresh_browser`]): the browser is
//!   started once for each page, with the page's address and a fresh
//!   profile, so the page is fetched whole, as a link from outside opens it.
//! - **Reached** ([`every_page_is_reached_from_its_channels_start_page`]):
//!   the browser is started once for each channel, at its start page, and
//!   every other page is reached in the same tab as a viewer reaches it,
//!   by the three digits of its number, typed on the page before it. (A
//!   page whose own script keeps the digits is left by starting the
//!   browser again at the start page. An address typed into the address
//!   field would open the channel afresh, REQ-7164 item 4, as the first
//!   pass does.) A
//!   page reached by its number is shown from what the channel already gave, its bundle `index.t42` among it
//!   (the engine's REQ-508, the browser's REQ-703), so this pass catches a
//!   bundle whose copy of a page differs from the page's own file: the
//!   ReGIS demonstration channel's of 13 December 2026, which held every
//!   page without its picture (DEC-8062), and which the first pass, like
//!   the channel's own gates, could not see.
//!
//! A page fails on any of:
//! - **a crash**: the browser ending by itself, or any line no healthy run
//!   writes, a panic's among them;
//! - **a helper's error line**: every line a helper writes is its report
//!   of how it is confined, the frame trace this test asks for, or an
//!   error, such as the decoder's `invalid value: rules of no table` of
//!   the ReGIS channel's pages 711 to 743 on 13 December 2026 (DEC-8053),
//!   which the standalone runner never met because it never encodes the
//!   messages between the browser's processes, and which the browser logged
//!   1,058 times without anything failing;
//! - **a helper restart** ([`Starts`]);
//! - **a page that stays blank when its page file says it should not**
//!   ([`Expectation`] and [`Seen`]);
//! - a page that never reaches the window, or processes that outlive the
//!   browser.
//!
//! **Blank.** The browser draws a page's header row, `P` and its number,
//! whatever the page holds, and its coloured links on row 24 when it has
//! them, so a page whose rows are all black is never pixel-blank, and a
//! window showing nothing at all is never the right answer. What the window
//! shows of a page is judged in its body, rows 1 to 23 of the page:
//! content when anything there differs from the screen colour around the
//! page. The page file is judged by the engine's own drawing of it, the
//! decoder's snapshot (`decoder::snapshot::draw`, REQ-6885: the sub-page as
//! a still, reveal off): it says the page has content when that still has
//! any dot of rows 1 to 23 in a colour other than the screen's, or is a
//! ReGIS picture; a page with a script of its own, named by its channel's
//! `channel.ttx` or by its TTI file's `JS` line, is drawn by that script and
//! has content too. A page fails as blank only when it has content and the
//! window showed none at every capture for [`CONTENT_WITHIN_TICKS`] after
//! the page arrived. A page whose file draws nothing in rows 1 to 23 (a
//! static black page) may look blank and passes; flashing and concealed
//! text are judged as the snapshot draws them, flash steady and reveal off.
//! The ReGIS channel's bundled pages above showed their header and links
//! and nothing in between, so they fail.
//!
//! **Where the page panel and its rows are.** Measured, not assumed: before
//! any channel, two pages of a fixture channel the test writes are opened,
//! one empty and one whose 24 rows are white. The white body, found as what
//! the two captures differ in by whole rows and columns, gives rows 1 to 24
//! and a point inside the page panel; the panel is then the region of the
//! empty page's capture of that point's colour, found by flood fill, which
//! the panel's border stops. The two pages also prove the instrument both
//! ways: the empty page and its file must be judged to have no content, the
//! white page and its file content.
//!
//! **What it needs**, and fails without (each test is ignored by the
//! ordinary test runs, and the full gate's Linux stage runs them,
//! `cargo test --release -p neoteletext --test every_page -- --ignored`):
//! - `sway` and `grim`, and `PipeWire`'s programs (`private_session`);
//! - for the reached pass, `wtype`, which types into the compositor;
//! - `NEOTELETEXT_EVERY_PAGE_CHANNELS`: a folder holding each channel's
//!   built folder under its short name, as a channel repository's
//!   `npm run build` writes it in `dist/<name>/` (for example
//!   `rsync -a ~/devel/neoteletext-channel-regisdemo/dist/ <folder>/`;
//!   a channel's stream files, built beside it in `dist/<name>-streams/`,
//!   go inside its `<name>/`, as its README says they are served). A folder with a
//!   `channel.ttx` is a channel; the conformance suite of REQ-8058 part 2
//!   joins the run as one more such folder. It is served on this computer,
//!   so the run needs no network.
//!
//! **Settings**, each optional:
//! - `NEOTELETEXT_EVERY_PAGE_ADDRESS`: the address the channels are opened
//!   at instead of the local server, such as `https://app.neottx.com/`
//!   (its page lists and page files are still read from the folder). Run so,
//!   the pass is gentle with a server that is not ours to load: one browser
//!   at a time, only the pages each channel's contents lists (pages a
//!   viewer can reach by its links), and at most one page every
//!   [`LIVE_PACE`];
//! - `NEOTELETEXT_EVERY_PAGE_PROGRAMS`: a folder of programs already built,
//!   used instead of building them, such as a release's;
//! - `NEOTELETEXT_EVERY_PAGE_ONLY`: the channels or pages to visit,
//!   separated by commas, each `name` or `name/NNN`;
//! - `NEOTELETEXT_EVERY_PAGE_WORKERS`: how many browsers run at once;
//! - `NEOTELETEXT_EVERY_PAGE_OUTPUT`: the folder the run's files go in,
//!   instead of the build's `target/tmp/`, so that a test program built on
//!   one computer can run on another with the programs it names.
//!
//! Each page's log, and the last capture of each page that failed (a PPM
//! file), are kept in `every-page-<pass>/` there, with `report.txt`.
#![cfg(all(target_os = "linux", feature = "interaction"))]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::cast_possible_truncation,
    reason = "a test"
)]
#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use interface_core::canvas::{CELL_HEIGHT, PAGE_WIDTH};
use neoteletext_core::consts::COLUMNS;
use neoteletext_core::limits::SUBCODE_ANY;
use neoteletext_web::channel::{CONTENTS_FILE, SETTINGS_FILE, SUBPAGES_EXTENSION, T42_EXTENSION, TTI_EXTENSION, page_folder};
use protocol::decoder::SnapshotImage;

mod private_session;
mod reference_channel;
use private_session::{MOST_SOCKET_PATH, POLL, SEARCH_PATH, Session};
use reference_channel::{Killed, build};

const CHANNELS_VARIABLE: &str = "NEOTELETEXT_EVERY_PAGE_CHANNELS";
const ADDRESS_VARIABLE: &str = "NEOTELETEXT_EVERY_PAGE_ADDRESS";
const PROGRAMS_VARIABLE: &str = "NEOTELETEXT_EVERY_PAGE_PROGRAMS";
const ONLY_VARIABLE: &str = "NEOTELETEXT_EVERY_PAGE_ONLY";
const WORKERS_VARIABLE: &str = "NEOTELETEXT_EVERY_PAGE_WORKERS";
const OUTPUT_VARIABLE: &str = "NEOTELETEXT_EVERY_PAGE_OUTPUT";

/// The browsers run at once unless `NEOTELETEXT_EVERY_PAGE_WORKERS` says
/// otherwise. Each is about ten processes (the broker, the trusted core,
/// the interface, the decoder, the fetcher, the sound helper, its
/// instrument process, a script host) with its own compositor and sound
/// server, mostly waiting, on the 20-thread gate machine it shares with
/// the other half of the full gate.
const DEFAULT_WORKERS: usize = 4;
/// Against a server that is not ours, one page at most this often: the
/// pace of a person stepping through pages (the owner's rule for sites
/// that are not ours, "pace like a human").
const LIVE_PACE: Duration = Duration::from_secs(5);

/// The release's own list of the programs it builds together, read so
/// that the browser tested is built as the release builds it: the same
/// packages in one build, so the same features.
const RELEASE_SCRIPT: &str = "../../scripts/release/build-linux.sh";
const RELEASE_PROGRAMS_LINE: &str = "programs=\"";
/// The program the person starts: the broker, which finds its helpers
/// beside itself.
const BROKER: &str = "neoteletext";

/// The private display: one output of the size DEVELOPMENT.md section 12.3
/// gives the private session, its window filling it with no border.
const OUTPUT: &str = "HEADLESS-1";
const OUTPUT_WIDTH: usize = 1280;
const OUTPUT_HEIGHT: usize = 800;
/// What the private session's compositor is: sway with wlroots' headless
/// back end, no input devices, and software drawing.
const COMPOSITOR: &str = "sway";
const COMPOSITOR_ENVIRONMENT: [(&str, &str); 3] = [("WLR_BACKENDS", "headless"), ("WLR_LIBINPUT_NO_DEVICES", "1"), ("WLR_RENDERER", "pixman")];
/// Its socket's name in the runtime folder begins so.
const WAYLAND_PREFIX: &str = "wayland-";
const LOCK_SUFFIX: &str = ".lock";
/// The screenshot program, which writes the display as PPM.
const SCREENSHOT: &str = "grim";
/// The program that types into the compositor, through its virtual
/// keyboard protocol, as a person types: the browser cannot be told to
/// change page any other way from outside (`docs/driving-the-browser.md`;
/// a second start hands its address to the running browser, which opens it
/// in a new tab, `outside.rs`).
const TYPIST: &str = "wtype";
/// A ceiling on the compositor's start, which takes about a second.
const COMPOSITOR_WITHIN: Duration = Duration::from_secs(30);

/// The page clock: the rules' and the scripts' tick (neoteletext-common's
/// page-rules.md, the engine's `TICKS_PER_SECOND`).
const TICKS_PER_SECOND: u64 = neoteletext_rules::limits::TICKS_PER_SECOND as u64;
const NANOSECONDS_PER_SECOND: u64 = 1_000_000_000;
/// After a page reaches the window, how long its processes are watched for
/// a restart or an error line: the regisdemo 743 fault restarted the
/// decoder about 24 times a second, so three seconds see dozens.
const WATCH_TICKS: u64 = 3 * TICKS_PER_SECOND;
/// The most a page has to show its content after it reached the window: a
/// page's script starts in a script host of its own, and a ReGIS picture
/// may be drawn at a paint rate. A page that shows it sooner is done
/// sooner.
const CONTENT_WITHIN_TICKS: u64 = 10 * TICKS_PER_SECOND;
/// How often the window is captured meanwhile.
const CAPTURE_EVERY_TICKS: u64 = TICKS_PER_SECOND / 2;
/// How long a page asked for by its number has to arrive before the page
/// left is taken to have kept the digits: a page of a channel on the same
/// machine arrives within a second, and a digit waits less than that for
/// the next.
const KEYED_WITHIN: Duration = Duration::from_secs(8);
/// Between the typist's keyboard, a new one each time, reaching the
/// compositor and its first key: a key pressed at once is lost, and with
/// it the number's first digit. Six frames at the display's 60 a second.
const KEYBOARD_TICKS: u64 = 6;
/// A ceiling on a page's arrival in the window from the browser's start,
/// or from its address being typed. On foundintelquiet4060 at a load
/// average of 120, on 13 December 2026, the first frame of a page came 7.6
/// to 10.4 seconds after the start, confining eight processes; idle, about
/// a second.
const ARRIVAL_WITHIN: Duration = Duration::from_secs(90);
/// A ceiling on every process of the browser ending once the broker is
/// killed: they end with it, and with them its standard error.
const ENDED_WITHIN: Duration = Duration::from_secs(30);

/// The lines a healthy run writes, other than the starts counted by
/// [`Starts`], each with why it is expected. Any other line fails its page.
const EXPECTED_LINES: [(&str, &str); 13] = [
    ("neoteletext: version ", "the broker's first line, with the trusted core's start"),
    ("neoteletext: the trusted core is confined: ", "decision 58: the report of each layer in force"),
    ("neoteletext: local access ", "the log of each local connection --allow-local-ips allows, and that it is on (DEC-7466)"),
    ("neoteletext: trusted core: confined: ", "decision 58"),
    ("neoteletext: interface: confined: ", "decision 58, as the trusted core is told it"),
    ("neoteletext-decoder: confined: ", "decision 58"),
    ("neoteletext-fetcher: confined: ", "decision 58"),
    ("neoteletext-interface: confined: ", "decision 58"),
    ("neoteletext-sound: confined: ", "decision 58"),
    ("neoteletext-sound: the instrument process is confined ", "decision 58, the instrument process's pipes reaching the sound helper"),
    ("neoteletext-instruments: confined: ", "decision 58"),
    ("neoteletext-script-host: confined: ", "decision 58"),
    ("neoteletext-interface: ", "the frame trace this test asks for (NEOTELETEXT_FRAME_TRACE, decision 117); the interface's other lines are refused below"),
];
/// Lines a healthy run writes, by how they end.
const EXPECTED_ENDINGS: [(&str, &str); 1] =
    [(" local access requests were not logged", "the broker's log of local access holds back a burst and says how many it held (its BROKER_LOG_WINDOW)")];
/// Lines a healthy run writes, by a part of them.
const EXPECTED_PARTS: [(&str, &str); 2] = [
    (": Unencrypted { connection: ", "the console's report of a channel served without TLS, as this computer's local server is"),
    (
        " has no precedence over other programs, and the sound may break up on a busy machine: ",
        "a thread of the sound's asks RealtimeKit, which refuses one of no desktop session, as the private one is (DEC-8106)",
    ),
];
/// Lines of the private session rather than the browser, each expected.
const SESSION_LINES: [(&str, &str); 2] = [
    ("neoteletext-chooser: the desktop portal's settings: no session bus", "the private session has no session bus, by design (DEVELOPMENT.md section 12.3)"),
    (
        "Failed to load cookie file from cookie",
        "the PulseAudio client library in the sound helper finds no cookie in the private home; pipewire-pulse needs none",
    ),
];
/// The interface's frame trace (`app/incoming.rs`, `app/frame.rs`); its
/// other lines are errors, which the trace's prefix would otherwise let
/// through.
const INTERFACE_TRACE: [&str; 2] = ["neoteletext-interface: frame at ", "neoteletext-interface: at "];
const INTERFACE: &str = "neoteletext-interface: ";
const INTERFACE_CONFINED: &str = "neoteletext-interface: confined: ";
/// The trace's lines that say a page's frame or picture reached the window
/// (`at N ms: frame V of page P of channel C`, `at N ms: picture K of page
/// P of channel C`), unlike its `page P of channel C updated`, which a page
/// the channel sent ahead also gives.
const ARRIVALS: [&str; 2] = [" ms: frame ", " ms: picture "];
/// The broker's line for each helper it starts (`processes.rs`'s `spawn`,
/// `instruments.rs`, `web.rs`): `neoteletext: the <helper> started
/// confined: <report>`.
const STARTED_BEFORE: &str = "neoteletext: the ";
const BROKER_PREFIX: &str = "neoteletext: ";
const STARTED_AFTER: &str = " started confined: ";
const DECODER: &str = "decoder";
const SCRIPT_HOST: &str = "script host";
const WEB_CLIENT: &str = "web client";

/// The fixture channel the test writes, served beside the channels: an
/// empty page, and a page whose 24 rows are white.
const FIXTURE: &str = "every-page-fixture";
const EMPTY_PAGE: u16 = 0x100;
const WHITE_PAGE: u16 = 0x101;
/// A TTI page (the format of MRG's Teletext Editor, as the engine reads
/// it), written as the channels write theirs: its number, page and
/// sub-code (`PN`, `mppss`), then its rows (`OL`). Each white row is two
/// spacing attributes written as TTI writes a control code, escape and the
/// code plus 0x40: Alpha White (0x07, `G`) and New Background (0x1D, `]`),
/// which paints the rest of the row in the foreground colour (EN 300 706
/// clause 12.2, Table 26).
const FIRST_SUB_CODE: &str = "00";
const WHITE_ROW: &str = "\u{1b}G\u{1b}]";
/// The rows below the header row 0 (EN 300 706 clause 9.3), which the
/// white page fills.
const FIRST_BODY_ROW: u16 = 1;
const LAST_ROW: u16 = 24;
/// The body judged: rows 1 to 23. Row 0 is the header row and row 24 the
/// row of a page's coloured links, which the browser draws for every page
/// that has them, whatever else it shows.
const LAST_BODY_ROW: u16 = LAST_ROW - 1;

/// The engine's sub-code for no particular sub-page: a page's first.
const FIRST_SUB_PAGE: u16 = SUBCODE_ANY;
/// A TTI file's line naming its sub-page's script (the engine's TTI reader,
/// `neoteletext-formats`' `tti/commands.rs`; neoteletext-common's
/// script-api.md section 12.4).
const TTI_SCRIPT_COMMAND: &str = "JS,";
/// The first part of a page's list of sub-pages, `NNN/0.sub`.
const FIRST_LIST_PART: &str = "0";

fn ticks(count: u64) -> Duration {
    Duration::from_nanos(count * NANOSECONDS_PER_SECOND / TICKS_PER_SECOND)
}

/// Whether `tool` is installed where the private session looks.
fn installed(tool: &str) -> bool {
    SEARCH_PATH.split(':').any(|folder| Path::new(folder).join(tool).is_file())
}

/// A page to visit.
#[derive(Clone, Debug)]
struct Page {
    channel: String,
    number: u16,
    expectation: Expectation,
}

impl Page {
    fn name(&self) -> String {
        format!("{}/{:03X}", self.channel, self.number)
    }
}

/// Whether a page has content in its body, by its file and its scripts,
/// and why.
#[derive(Clone, Debug)]
struct Expectation {
    content: bool,
    /// It has a script of its own, which may take the digits typed on it.
    scripted: bool,
    why: String,
}

/// What a capture shows of a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    /// The page panel is one colour.
    Nothing,
    /// Something is drawn in the panel, but nothing in the body: the header
    /// row, the links row, or both.
    HeaderAndLinks,
    /// Something is drawn in the body.
    Content,
}

/// A capture of the display.
#[derive(Clone)]
struct Image {
    width: usize,
    height: usize,
    pixels: Vec<[u8; 3]>,
}

impl Image {
    fn at(&self, x: usize, y: usize) -> [u8; 3] {
        self.pixels[y * self.width + x]
    }

    /// Reads PPM's binary form, P6 with 8-bit samples, as `grim -t ppm`
    /// writes it (netpbm's ppm(5)).
    fn from_ppm(bytes: &[u8]) -> Self {
        let mut fields = Vec::new();
        let mut at = 0;
        while fields.len() < 4 {
            while bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            let start = at;
            while !bytes[at].is_ascii_whitespace() {
                at += 1;
            }
            fields.push(std::str::from_utf8(&bytes[start..at]).unwrap().to_owned());
        }
        // One whitespace byte ends the header.
        at += 1;
        assert_eq!((fields[0].as_str(), fields[3].as_str()), ("P6", "255"), "a capture is binary PPM with 8-bit samples");
        let (width, height): (usize, usize) = (fields[1].parse().unwrap(), fields[2].parse().unwrap());
        let pixels: Vec<[u8; 3]> = bytes[at..].as_chunks::<3>().0.to_vec();
        assert_eq!(pixels.len(), width * height, "a capture's pixels");
        Self { width, height, pixels }
    }

    fn to_ppm(&self) -> Vec<u8> {
        let mut bytes = format!("P6\n{} {}\n255\n", self.width, self.height).into_bytes();
        bytes.extend(self.pixels.iter().flatten());
        bytes
    }
}

/// A rectangle of a capture, its right and bottom edges excluded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Area {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
}

impl Area {
    fn contains(&self, other: &Self) -> bool {
        self.x0 <= other.x0 && self.y0 <= other.y0 && other.x1 <= self.x1 && other.y1 <= self.y1
    }

    fn any(&self, image: &Image, wanted: impl Fn([u8; 3]) -> bool) -> bool {
        (self.y0..self.y1).any(|y| (self.x0..self.x1).any(|x| wanted(image.at(x, y))))
    }
}

/// Where a page is drawn in a capture, as [`calibrate`] measured it.
#[derive(Clone, Copy, Debug)]
struct Geometry {
    /// The page panel: the page and the screen colour around it.
    panel: Area,
    /// Rows 1 to 23 across the page.
    body: Area,
}

/// What `image` shows of a page: the screen colour is the panel's left
/// edge halfway down the body, which is the screen around the page; drawn
/// is any pixel of another colour.
fn judge(image: &Image, geometry: &Geometry) -> Seen {
    let screen = image.at(geometry.panel.x0, usize::midpoint(geometry.body.y0, geometry.body.y1));
    if geometry.body.any(image, |pixel| pixel != screen) {
        Seen::Content
    } else if geometry.panel.any(image, |pixel| pixel != screen) {
        Seen::HeaderAndLinks
    } else {
        Seen::Nothing
    }
}

/// The white page's body: the rows and columns in which `white` differs
/// from `empty` across more than half the most any row or column does,
/// which leaves out the few pixels of a page number that differs between
/// the two (in the address field, the page list and the header row).
fn white_body(empty: &Image, white: &Image) -> Option<Area> {
    let mut columns = vec![0_usize; white.width];
    let mut rows = vec![0_usize; white.height];
    for (y, row) in rows.iter_mut().enumerate() {
        for (x, column) in columns.iter_mut().enumerate() {
            if white.at(x, y) != empty.at(x, y) {
                *column += 1;
                *row += 1;
            }
        }
    }
    let span = |counts: &[usize]| {
        let most = counts.iter().copied().max().unwrap_or(0);
        let wide: Vec<usize> = (0..counts.len()).filter(|&at| most > 0 && counts[at] * 2 > most).collect();
        Some((*wide.first()?, *wide.last()? + 1))
    };
    let ((x0, x1), (y0, y1)) = (span(&columns)?, span(&rows)?);
    Some(Area { x0, y0, x1, y1 })
}

/// The region of `image` of the colour at (`x`, `y`) that is joined to it,
/// as the bounding rectangle of a flood fill.
fn flood(image: &Image, x: usize, y: usize) -> Area {
    let colour = image.at(x, y);
    let mut seen = vec![false; image.width * image.height];
    let mut next = vec![(x, y)];
    let mut area = Area { x0: x, y0: y, x1: x + 1, y1: y + 1 };
    seen[y * image.width + x] = true;
    while let Some((x, y)) = next.pop() {
        area = Area { x0: area.x0.min(x), y0: area.y0.min(y), x1: area.x1.max(x + 1), y1: area.y1.max(y + 1) };
        let neighbours = [(x.wrapping_sub(1), y), (x + 1, y), (x, y.wrapping_sub(1)), (x, y + 1)];
        for (nx, ny) in neighbours {
            if nx < image.width && ny < image.height && !seen[ny * image.width + nx] && image.at(nx, ny) == colour {
                seen[ny * image.width + nx] = true;
                next.push((nx, ny));
            }
        }
    }
    area
}

/// What a page's file and its scripts say of its content.
fn expectation(folder: &Path, number: u16, script: Option<&str>) -> Expectation {
    if let Some(script) = script {
        return Expectation { content: true, scripted: true, why: format!("its channel gives it a script of its own, {script}") };
    }
    let Some(file) = page_file(folder, number) else {
        return Expectation { content: false, scripted: false, why: String::from("it has no page file and no script of its own") };
    };
    let bytes = std::fs::read(&file).unwrap();
    if file.extension().is_some_and(|extension| format!(".{}", extension.to_string_lossy()) == TTI_EXTENSION)
        && bytes.split(|&byte| byte == b'\n').any(|line| line.starts_with(TTI_SCRIPT_COMMAND.as_bytes()))
    {
        return Expectation { content: true, scripted: true, why: format!("its page file {} names a script of its own", file.display()) };
    }
    match decoder::snapshot::draw(number, FIRST_SUB_PAGE, &bytes) {
        Ok(snapshot) => match snapshot.image {
            SnapshotImage::Regis(_) => Expectation { content: true, scripted: false, why: format!("its page file {} holds a ReGIS picture", file.display()) },
            SnapshotImage::Frame { palette, screen, indices } => {
                let screen = palette.get(usize::from(screen)).copied();
                let row_dots = usize::from(CELL_HEIGHT) * usize::from(PAGE_WIDTH);
                let body = indices.get(usize::from(FIRST_BODY_ROW) * row_dots..(usize::from(LAST_BODY_ROW) + 1) * row_dots).unwrap_or_default();
                if body.iter().any(|&index| palette.get(usize::from(index)).copied() != screen) {
                    Expectation {
                        content: true,
                        scripted: false,
                        why: format!("the engine draws its page file {} with something in rows 1 to 23", file.display()),
                    }
                } else {
                    Expectation {
                        content: false,
                        scripted: false,
                        why: format!("the engine draws nothing in rows 1 to 23 of its page file {}", file.display()),
                    }
                }
            }
        },
        Err(refusal) => {
            Expectation { content: false, scripted: false, why: format!("the engine drew no snapshot of its page file {}: {refusal:?}", file.display()) }
        }
    }
}

/// The file a page's first sub-page is in: `NNN.t42` or `NNN.tti`, or,
/// for a page of several sub-pages, the first its list names.
fn page_file(folder: &Path, number: u16) -> Option<PathBuf> {
    let name = format!("{number:03X}");
    for extension in [T42_EXTENSION, TTI_EXTENSION] {
        let file = folder.join(format!("{name}{extension}"));
        if file.is_file() {
            return Some(file);
        }
    }
    let list = std::fs::read(folder.join(&name).join(format!("{FIRST_LIST_PART}{SUBPAGES_EXTENSION}"))).ok()?;
    let part = neoteletext_web::subpages::read(&list).ok()?;
    let first = part.entries.flatten().next()?;
    Some(folder.join(&name).join(format!("{:04X}{T42_EXTENSION}", first.subcode.value())))
}

/// A channel to visit: its short name, its start page and its pages.
struct Channel {
    name: String,
    start: u16,
    pages: Vec<Page>,
}

/// The channel in `folder`: its pages are those its contents file lists,
/// and unless `linked_only`, those with a file of their own and those its
/// `channel.ttx` gives a script; its start page is its `channel.ttx`'s.
fn channel(name: &str, folder: &Path, linked_only: bool) -> Channel {
    let settings = std::fs::read(folder.join(SETTINGS_FILE)).unwrap();
    let base = neoteletext_web::url::Url::parse(&format!("http://127.0.0.1/{name}/{SETTINGS_FILE}")).unwrap();
    let start = neoteletext_web::descriptor::Descriptor::parse_channel(&settings, &base)
        .unwrap_or_else(|error| panic!("{name}'s {SETTINGS_FILE}: {error:?}"))
        .initial_page
        .mpp();
    let mut scripts: BTreeMap<u16, String> = BTreeMap::new();
    neoteletext_web::descriptor::page_scripts(&settings, &mut |page, sub, script| {
        if sub.is_none() {
            scripts.insert(page.mpp(), script.as_str().to_owned());
        }
    })
    .unwrap_or_else(|error| panic!("{name}'s {SETTINGS_FILE}: {error:?}"));
    let mut numbers = BTreeSet::from([start]);
    if let Ok(contents) = std::fs::read(folder.join(CONTENTS_FILE)) {
        let entries = neoteletext_web::contents::read(&contents).unwrap_or_else(|error| panic!("{name}'s {CONTENTS_FILE}: {error:?}"));
        for entry in entries.flatten() {
            if let neoteletext_web::contents::Entry::Page { page, .. } = entry {
                numbers.insert(page.mpp());
            }
        }
    }
    if !linked_only {
        numbers.extend(scripts.keys().copied());
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            let stem = file.strip_suffix(T42_EXTENSION).or_else(|| file.strip_suffix(TTI_EXTENSION));
            if let Some(page) = stem.and_then(page_folder) {
                numbers.insert(page.mpp());
            }
        }
    }
    let pages = numbers
        .into_iter()
        .map(|number| Page { channel: name.to_owned(), number, expectation: expectation(folder, number, scripts.get(&number).map(String::as_str)) })
        .collect();
    Channel { name: name.to_owned(), start, pages }
}

/// Every channel in `root`, with the pages `only` picks.
fn every_channel(root: &Path, only: Option<&str>, linked_only: bool) -> Vec<Channel> {
    let picks: Option<Vec<&str>> = only.map(|only| only.split(',').map(str::trim).filter(|pick| !pick.is_empty()).collect());
    let mut folders: Vec<(String, PathBuf)> = std::fs::read_dir(root)
        .unwrap_or_else(|error| panic!("{}: {error}", root.display()))
        .flatten()
        .map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path()))
        .filter(|(_, folder)| folder.join(SETTINGS_FILE).is_file())
        .collect();
    folders.sort();
    let mut channels = Vec::new();
    for (name, folder) in folders {
        if picks.as_ref().is_some_and(|picks| !picks.iter().any(|pick| *pick == name || pick.starts_with(&format!("{name}/")))) {
            continue;
        }
        let mut found = channel(&name, &folder, linked_only);
        found.pages.retain(|page| picks.as_ref().is_none_or(|picks| picks.iter().any(|pick| *pick == page.channel || *pick == page.name())));
        if !found.pages.is_empty() {
            channels.push(found);
        }
    }
    channels
}

/// The programs the release builds together, from its script.
fn release_programs() -> Vec<String> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join(RELEASE_SCRIPT);
    let text = std::fs::read_to_string(&script).unwrap();
    let line = text.lines().find_map(|line| line.strip_prefix(RELEASE_PROGRAMS_LINE)).unwrap_or_else(|| panic!("{} names no programs", script.display()));
    line.trim_end_matches('"').split_whitespace().map(str::to_owned).collect()
}

/// The folder of the programs tested: those named, or those built here as
/// the release builds them.
fn programs() -> PathBuf {
    if let Some(folder) = std::env::var_os(PROGRAMS_VARIABLE).map(PathBuf::from) {
        assert!(folder.join(BROKER).is_file(), "{PROGRAMS_VARIABLE}: {} has no {BROKER}", folder.display());
        return folder;
    }
    #[expect(clippy::assertions_on_constants, reason = "a debug build of the test is refused as it runs, so that it still compiles for the other checks")]
    let () = assert!(
        !cfg!(debug_assertions),
        "the browser tested is the release's: run this test with --release, or name a folder of programs in {PROGRAMS_VARIABLE}"
    );
    let names = release_programs();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    build(&names, None)
}

/// One private session with its compositor: where one browser runs at a
/// time.
struct Worker {
    session: Session,
    _sound: [Killed; 3],
    _compositor: Killed,
    display: String,
    /// The folder of this worker's files: each browser's home is made here
    /// afresh.
    folder: PathBuf,
}

impl Worker {
    fn start(folder: &Path) -> Self {
        let session = Session::new(&folder.join("home"), &folder.join("r"), &[]);
        let sound = session.sound_server();
        let configuration = session.home.join("sway.conf");
        std::fs::write(&configuration, format!("output {OUTPUT} resolution {OUTPUT_WIDTH}x{OUTPUT_HEIGHT}\ndefault_border none\n")).unwrap();
        let log = std::fs::File::create(folder.join("compositor.log")).unwrap();
        let mut compositor = Command::new(COMPOSITOR);
        session.environment(&mut compositor).envs(COMPOSITOR_ENVIRONMENT).arg("-c").arg(&configuration);
        let compositor = Killed::new(compositor.stdin(Stdio::null()).stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap());
        let deadline = Instant::now() + COMPOSITOR_WITHIN;
        let display = loop {
            let found = std::fs::read_dir(session.runtime())
                .unwrap()
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .find(|name| name.starts_with(WAYLAND_PREFIX) && !name.ends_with(LOCK_SUFFIX));
            if let Some(display) = found {
                break display;
            }
            assert!(Instant::now() < deadline, "{COMPOSITOR} made no display within {COMPOSITOR_WITHIN:?}; its log is in {}", folder.display());
            std::thread::sleep(POLL);
        };
        assert!(session.runtime().join(&display).as_os_str().len() <= MOST_SOCKET_PATH, "the display's socket path is too long");
        Self { session, _sound: sound, _compositor: compositor, display, folder: folder.to_path_buf() }
    }

    /// `program`, in the session and on its display.
    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        self.session.environment(&mut command).env("WAYLAND_DISPLAY", &self.display);
        command
    }

    /// The display as it is now.
    fn capture(&self) -> Image {
        let output = self.command(SCREENSHOT).args(["-t", "ppm", "-"]).stdin(Stdio::null()).stderr(Stdio::piped()).output().unwrap();
        assert!(output.status.success(), "{SCREENSHOT} failed: {}", String::from_utf8_lossy(&output.stderr));
        Image::from_ppm(&output.stdout)
    }

    /// Types the number of page `number`, as a viewer does on the page open.
    fn type_number(&self, number: u16) {
        let pause = ticks(KEYBOARD_TICKS).as_millis().to_string();
        let output = self.command(TYPIST).args(["-s", &pause, &format!("{number:03X}")]).stdin(Stdio::null()).stderr(Stdio::piped()).output().unwrap();
        assert!(output.status.success(), "{TYPIST} failed: {}", String::from_utf8_lossy(&output.stderr));
    }

    /// Starts a browser at `address` with a fresh profile.
    fn browser(&self, programs: &Path, address: &str, local: bool) -> Browser {
        let home = self.folder.join("browser");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let mut browser = Command::new(programs.join(BROKER));
        self.session.environment_with_home(&mut browser, &home).env("WAYLAND_DISPLAY", &self.display).env("NEOTELETEXT_FRAME_TRACE", "1");
        browser.arg("--no-keychain");
        if local {
            browser.arg("--allow-local-ips=127.0.0.1");
        }
        let mut child = browser.arg(address).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
        let said = BufReader::new(child.stderr.take().unwrap());
        let (lines, heard) = mpsc::channel();
        std::thread::spawn(move || {
            let mut said = said;
            let mut line = Vec::new();
            while said.read_until(b'\n', &mut line).is_ok_and(|read| read > 0) {
                if lines.send(String::from_utf8_lossy(&line).trim_end().to_owned()).is_err() {
                    return;
                }
                line.clear();
            }
        });
        Browser { child, heard, home, ended_by_itself: None }
    }

    /// Watches `browser` from `began` until page `number` reaches the
    /// window, then for [`WATCH_TICKS`], capturing the window until `shown`
    /// holds of a capture or [`CONTENT_WITHIN_TICKS`] pass when `content`
    /// is looked for.
    fn watch(&self, browser: &mut Browser, began: Instant, within: Duration, number: u16, content: bool, shown: &dyn Fn(&Image) -> bool) -> Step {
        let mut step = Step { lines: Vec::new(), arrived_after: None, shown: false, last: None, took: Duration::ZERO };
        let arrival = format!(" of page {number:03X} of channel ");
        let mut arrived: Option<Instant> = None;
        let mut next_capture = None;
        loop {
            let now = Instant::now();
            if let Some(at) = arrived {
                let watched = now >= at + ticks(WATCH_TICKS);
                if watched && (step.shown || !content || now >= at + ticks(CONTENT_WITHIN_TICKS)) {
                    break;
                }
                if next_capture.is_some_and(|next| now >= next) {
                    let image = self.capture();
                    step.shown |= shown(&image);
                    step.last = Some(image);
                    next_capture = Some(now + ticks(CAPTURE_EVERY_TICKS));
                }
            } else if now >= began + within {
                break;
            }
            if browser.ended_by_itself.is_none()
                && let Ok(Some(status)) = browser.child.try_wait()
            {
                browser.ended_by_itself = Some(status.to_string());
            }
            if browser.ended_by_itself.is_some() {
                // What it wrote before it ended is still to be read.
                while let Ok(line) = browser.heard.try_recv() {
                    step.lines.push(line);
                }
                break;
            }
            match browser.heard.recv_timeout(ticks(1)) {
                Ok(line) => {
                    if arrived.is_none() && line.starts_with(INTERFACE_TRACE[1]) && line.contains(&arrival) && ARRIVALS.iter().any(|kind| line.contains(kind)) {
                        let at = Instant::now();
                        arrived = Some(at);
                        step.arrived_after = Some(at - began);
                        next_capture = Some(at);
                    }
                    step.lines.push(line);
                }
                Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => {}
            }
        }
        step.took = began.elapsed();
        step
    }
}

/// A running browser, its standard error read line by line.
struct Browser {
    child: Child,
    heard: mpsc::Receiver<String>,
    home: PathBuf,
    ended_by_itself: Option<String>,
}

impl Browser {
    /// Ends the broker, whose helpers end with it, and gives what was
    /// written after, and whether anything still held its standard error
    /// [`ENDED_WITHIN`] later.
    fn end(mut self) -> (Vec<String>, bool) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let mut after = Vec::new();
        let deadline = Instant::now() + ENDED_WITHIN;
        let outlived = loop {
            match self.heard.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(line) => after.push(line),
                Err(mpsc::RecvTimeoutError::Disconnected) => break false,
                Err(mpsc::RecvTimeoutError::Timeout) => break true,
            }
        };
        let _ = std::fs::remove_dir_all(&self.home);
        (after, outlived)
    }
}

/// What the watch of one page saw.
struct Step {
    lines: Vec<String>,
    arrived_after: Option<Duration>,
    /// Whether any capture showed what the watch looked for.
    shown: bool,
    last: Option<Image>,
    took: Duration,
}

/// The helper a line says the broker started, if it is such a line.
fn started(line: &str) -> Option<&str> {
    line.strip_prefix(STARTED_BEFORE)?.split_once(STARTED_AFTER).map(|(helper, _)| helper)
}

/// The helpers one browser has started, against what one tab of one
/// channel starts: each helper once, but for the script host, which may
/// start for each page (a channel's scripts run in one, started when its
/// first context opens, `scripts.rs`), the web client, which goes with the
/// script host it serves (one that ends by itself is logged as a fault,
/// which no healthy run writes), and the decoder, which is started
/// again with twice the room each time its store fills, from its first
/// size to its most (decision 47). Anything more is a restart.
#[derive(Default)]
struct Starts(BTreeMap<String, usize>);

impl Starts {
    /// The most starts of `helper` in one browser that went to `pages`
    /// pages.
    fn allowed(helper: &str, pages: usize) -> usize {
        match helper {
            DECODER => 1 + usize::try_from((protocol::decoder::MAX_STORE_PAGES / protocol::decoder::FIRST_STORE_PAGES).ilog2()).unwrap(),
            SCRIPT_HOST | WEB_CLIENT => pages,
            _ => 1,
        }
    }

    /// Counts `step`'s starts, and says each helper started more often than
    /// `pages` pages allow.
    fn count(&mut self, step: &Step, pages: usize) -> Vec<String> {
        let mut faults = Vec::new();
        for helper in step.lines.iter().filter_map(|line| started(line)) {
            let count = self.0.entry(helper.to_owned()).or_default();
            *count += 1;
            if *count == Self::allowed(helper, pages) + 1 {
                faults.push(format!("the {helper} was started more than {} times for {pages} pages: a restart", Self::allowed(helper, pages)));
            }
        }
        faults
    }
}

/// Whether a healthy run writes `line`.
fn expected(line: &str) -> bool {
    if line.starts_with(INTERFACE) && !line.starts_with(INTERFACE_CONFINED) {
        return INTERFACE_TRACE.iter().any(|trace| line.starts_with(trace));
    }
    started(line).is_some()
        || EXPECTED_LINES.iter().chain(&SESSION_LINES).any(|(start, _)| line.starts_with(start))
        || EXPECTED_ENDINGS.iter().any(|(ending, _)| line.starts_with(BROKER_PREFIX) && line.ends_with(ending))
        || EXPECTED_PARTS.iter().any(|(part, _)| line.starts_with(BROKER_PREFIX) && line.contains(part))
}

/// The lines of `step` no healthy run writes, each once with its count.
fn unexpected(step: &Step) -> Vec<String> {
    let mut lines: BTreeMap<&str, usize> = BTreeMap::new();
    for line in step.lines.iter().filter(|line| !expected(line)) {
        *lines.entry(line).or_default() += 1;
    }
    lines.into_iter().map(|(line, count)| format!("a line no healthy run writes, {count} times: {line}")).collect()
}

/// Why the watch of `page` failed, beside its helpers' starts.
fn faults(step: &Step, page: &Page, browser: &Browser) -> Vec<String> {
    let mut faults = Vec::new();
    if let Some(status) = &browser.ended_by_itself {
        faults.push(format!("the browser ended by itself: {status}"));
    }
    faults.extend(unexpected(step));
    match step.arrived_after {
        None if browser.ended_by_itself.is_none() => faults.push(format!("the page never reached the window within {ARRIVAL_WITHIN:?}")),
        Some(_) if page.expectation.content && !step.shown => {
            let seen = step.last.as_ref().map_or("never captured", |_| "with nothing in rows 1 to 23");
            faults.push(format!("the page stayed {seen} for {CONTENT_WITHIN_TICKS} ticks after it arrived, though {}", page.expectation.why));
        }
        _ => {}
    }
    faults
}

/// A local server of `folder`'s files, as a channel's static host serves
/// them (the standalone runner's, with the media types script-api.md
/// section 12.2 asks for): its address, ending in `/`.
fn serve(folder: &Path) -> String {
    script_run::live::serve(folder).unwrap_or_else(|failure| panic!("the local server of {}: {failure:?}", folder.display()))
}

/// Writes the fixture channel into `folder`.
fn write_fixture(folder: &Path) {
    std::fs::create_dir_all(folder).unwrap();
    std::fs::write(folder.join(SETTINGS_FILE), format!("{{\"name\": \"Every page fixture\", \"initial_page\": \"{EMPTY_PAGE:03X}\"}}\n")).unwrap();
    std::fs::write(folder.join(format!("{EMPTY_PAGE:03X}{TTI_EXTENSION}")), format!("PN,{EMPTY_PAGE:03X}{FIRST_SUB_CODE}\n")).unwrap();
    let mut white = format!("PN,{WHITE_PAGE:03X}{FIRST_SUB_CODE}\n");
    for row in FIRST_BODY_ROW..=LAST_ROW {
        writeln!(white, "OL,{row},{WHITE_ROW}").unwrap();
    }
    std::fs::write(folder.join(format!("{WHITE_PAGE:03X}{TTI_EXTENSION}")), white).unwrap();
}

/// Opens the fixture page `number` in a fresh browser, and fails unless
/// it passes every check.
fn fixture_page(worker: &Worker, programs: &Path, fixture: &str, page: &Page, shown: &dyn Fn(&Image) -> bool) -> Step {
    let began = Instant::now();
    let mut browser = worker.browser(programs, &format!("{fixture}{:03X}", page.number), true);
    let step = worker.watch(&mut browser, began, ARRIVAL_WITHIN, page.number, page.expectation.content, shown);
    let mut found = faults(&step, page, &browser);
    found.extend(Starts::default().count(&step, 1));
    let (after, outlived) = browser.end();
    assert!(found.is_empty() && !outlived, "the fixture's page {}: {found:?}; outlived: {outlived}; its log: {:?} then {after:?}", page.name(), step.lines);
    step
}

/// Finds the page panel and its body with the fixture's two pages, and
/// proves the instrument on them both ways (the module's documentation).
fn calibrate(worker: &Worker, programs: &Path, fixture_folder: &Path, fixture: &str) -> Geometry {
    let page = |number| Page { channel: String::from(FIXTURE), number, expectation: expectation(fixture_folder, number, None) };
    let (empty_page, white_page) = (page(EMPTY_PAGE), page(WHITE_PAGE));
    assert!(!empty_page.expectation.content, "the empty page's file has no content: {}", empty_page.expectation.why);
    assert!(white_page.expectation.content, "the white page's file has content: {}", white_page.expectation.why);
    let empty = fixture_page(worker, programs, fixture, &empty_page, &|_| false);
    let empty_image = empty.last.unwrap_or_else(|| panic!("the fixture's empty page was never captured"));
    let white = fixture_page(worker, programs, fixture, &white_page, &|image| white_body(&empty_image, image).is_some());
    let white_image = white.last.unwrap_or_else(|| panic!("the fixture's white page was never captured"));
    // Kept beside the fixture, for when they are judged otherwise.
    for (name, image) in [("empty.ppm", &empty_image), ("white.ppm", &white_image)] {
        std::fs::write(fixture_folder.with_file_name(name), image.to_ppm()).unwrap();
    }
    let rows = white_body(&empty_image, &white_image).expect("the white page's rows are found");
    let panel = flood(&empty_image, usize::midpoint(rows.x0, rows.x1), usize::midpoint(rows.y0, rows.y1));
    let window = Area { x0: 0, y0: 0, x1: empty_image.width, y1: empty_image.height };
    assert!(panel.contains(&rows) && panel != window && panel.x0 > 0 && panel.y0 > 0, "the page panel {panel:?} holds the rows {rows:?} and is bounded");
    // The white rows are 1 to 24; the body judged ends where row 24 begins.
    let white_rows = usize::from(LAST_ROW - FIRST_BODY_ROW + 1);
    let body_rows = usize::from(LAST_BODY_ROW - FIRST_BODY_ROW + 1);
    // Across the page's 40 columns, not the panel: the tab that opens the
    // side panel lies on the panel's right edge. A white row's first cell
    // is its colour's spacing attribute, so 39 of the 40 are white.
    let column = (rows.x1 - rows.x0) / (COLUMNS - 1);
    let body = Area { x0: rows.x0.saturating_sub(column), y0: rows.y0, x1: rows.x1, y1: rows.y0 + (rows.y1 - rows.y0) * body_rows / white_rows };
    let geometry = Geometry { panel, body };
    assert_eq!(judge(&empty_image, &geometry), Seen::HeaderAndLinks, "the empty page shows its header row alone");
    assert_eq!(judge(&white_image, &geometry), Seen::Content, "the white page shows content");
    println!("every page: the page panel is {panel:?} and its rows 1 to 23 {body:?} of the {}x{} display", empty_image.width, empty_image.height);
    geometry
}

/// The outcome of one page.
struct Outcome {
    page: Page,
    /// The page it was reached from, in the reached pass.
    from: Option<u16>,
    faults: Vec<String>,
    arrived_after: Option<Duration>,
    took: Duration,
}

/// The two passes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pass {
    Opened,
    Reached,
}

impl Pass {
    const fn name(self) -> &'static str {
        match self {
            Self::Opened => "opened",
            Self::Reached => "reached",
        }
    }
}

/// What every worker shares.
struct Run {
    pass: Pass,
    programs: PathBuf,
    /// The channels' address, ending in `/`.
    base: String,
    /// Whether it is this computer's server.
    local: bool,
    geometry: Geometry,
    logs: PathBuf,
    /// When the last page was asked for, against a server not ours.
    paced: Option<Mutex<Instant>>,
}

impl Run {
    /// Waits until a page may be asked for of a server not ours.
    fn pace(&self) {
        if let Some(last) = &self.paced {
            let mut last = last.lock().unwrap();
            let due = *last + LIVE_PACE;
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            *last = Instant::now();
        }
    }

    fn address(&self, page: &Page) -> String {
        format!("{}{}/{:03X}", self.base, page.channel, page.number)
    }

    /// Keeps a page's log, and its last capture when it failed, and says
    /// how it went.
    fn keep(&self, step: &Step, outcome: &Outcome, after: &[String]) {
        let file = outcome.page.name().replace('/', "-");
        let ended = if after.is_empty() { String::new() } else { format!("-- the browser was ended here --\n{}\n", after.join("\n")) };
        std::fs::write(self.logs.join(format!("{file}.log")), step.lines.join("\n") + "\n" + &ended).unwrap();
        if !outcome.faults.is_empty()
            && let Some(image) = &step.last
        {
            std::fs::write(self.logs.join(format!("{file}.ppm")), image.to_ppm()).unwrap();
        }
        println!(
            "every page {}: {}{}: {} in {:.1} s{}",
            self.pass.name(),
            outcome.page.name(),
            outcome.from.map(|from| format!(" from {from:03X}")).unwrap_or_default(),
            if outcome.faults.is_empty() { "passed" } else { "FAILED" },
            outcome.took.as_secs_f64(),
            outcome.faults.first().map(|fault| format!(": {fault}")).unwrap_or_default()
        );
    }

    fn shown(&self) -> impl Fn(&Image) -> bool + '_ {
        move |image: &Image| judge(image, &self.geometry) == Seen::Content
    }

    /// The opened pass's page: a fresh browser at its address.
    fn open(&self, worker: &Worker, page: Page) -> Outcome {
        self.pace();
        let began = Instant::now();
        let mut browser = worker.browser(&self.programs, &self.address(&page), self.local);
        let step = worker.watch(&mut browser, began, ARRIVAL_WITHIN, page.number, page.expectation.content, &self.shown());
        let mut found = faults(&step, &page, &browser);
        found.extend(Starts::default().count(&step, 1));
        let (after, outlived) = browser.end();
        if outlived {
            found.push(format!("processes of the browser were still writing {ENDED_WITHIN:?} after it was ended"));
        }
        let outcome = Outcome { page, from: None, faults: found, arrived_after: step.arrived_after, took: step.took };
        self.keep(&step, &outcome, &after);
        outcome
    }

    /// The reached pass's channel: one browser at its start page, then
    /// every other page asked for by its number in the same tab. A
    /// browser that ends by itself is started again at the start page.
    fn reach(&self, worker: &Worker, channel: Channel) -> Vec<Outcome> {
        let mut outcomes = Vec::new();
        let start = channel.pages.iter().find(|page| page.number == channel.start).cloned().unwrap_or_else(|| Page {
            channel: channel.name.clone(),
            number: channel.start,
            expectation: Expectation { content: false, scripted: false, why: String::from("it is the start page, which this run does not judge") },
        });
        let mut rest: VecDeque<Page> = channel.pages.into_iter().filter(|page| page.number != channel.start).collect();
        while !rest.is_empty() || outcomes.is_empty() {
            self.pace();
            let began = Instant::now();
            let mut browser = worker.browser(&self.programs, &format!("{}{}/", self.base, channel.name), self.local);
            let mut starts = Starts::default();
            let mut pages = 1;
            let step = worker.watch(&mut browser, began, ARRIVAL_WITHIN, start.number, start.expectation.content, &self.shown());
            let mut found = faults(&step, &start, &browser);
            found.extend(starts.count(&step, pages));
            let (arrived_after, took) = (step.arrived_after, step.took);
            let mut last = (step, Outcome { page: start.clone(), from: None, faults: found, arrived_after, took });
            let mut from = start.number;
            let mut from_scripted = start.expectation.scripted;
            if browser.ended_by_itself.is_some() {
                // It ends at its start page: the rest cannot be reached.
                for page in rest.drain(..) {
                    let fault = format!("not reached: the browser ended by itself at the start page {:03X}", start.number);
                    outcomes.push(Outcome { page, from: Some(start.number), faults: vec![fault], arrived_after: None, took: Duration::ZERO });
                }
            }
            while browser.ended_by_itself.is_none()
                && let Some(page) = rest.pop_front()
            {
                self.pace();
                let began = Instant::now();
                worker.type_number(page.number);
                pages += 1;
                let within = if from_scripted && from != start.number { KEYED_WITHIN } else { ARRIVAL_WITHIN };
                let mut step = worker.watch(&mut browser, began, within, page.number, page.expectation.content, &self.shown());
                if step.arrived_after.is_none() && browser.ended_by_itself.is_none() && within == KEYED_WITHIN {
                    // The page left kept the digits, as a page of keys may:
                    // what the digits did there is that page's, and this
                    // page is reached from the start page of a new browser.
                    last.1.faults.extend(unexpected(&step));
                    last.0.lines.append(&mut step.lines);
                    rest.push_front(page);
                    break;
                }
                // The page before is kept once the browser is known to be
                // alive past it.
                self.keep(&last.0, &last.1, &[]);
                record(&mut outcomes, last.1);
                let mut found = faults(&step, &page, &browser);
                found.extend(starts.count(&step, pages));
                let (arrived_after, took) = (step.arrived_after, step.took);
                last = (step, Outcome { page, from: Some(from), faults: found, arrived_after, took });
                from = last.1.page.number;
                from_scripted = last.1.page.expectation.scripted;
            }
            let (after, outlived) = browser.end();
            if outlived {
                last.1.faults.push(format!("processes of the browser were still writing {ENDED_WITHIN:?} after it was ended"));
            }
            self.keep(&last.0, &last.1, &after);
            record(&mut outcomes, last.1);
        }
        outcomes
    }
}

/// Adds `outcome`, but a start page's only once unless it failed: a channel
/// is started again after each page that keeps the digits typed on it.
fn record(outcomes: &mut Vec<Outcome>, outcome: Outcome) {
    if outcome.from.is_some() || outcomes.is_empty() || !outcome.faults.is_empty() {
        outcomes.push(outcome);
    }
}

/// What a pass found, as its report's text.
fn report(pass: Pass, outcomes: &[Outcome], elapsed: Duration, workers: usize) -> String {
    let mut report = String::new();
    let failed = outcomes.iter().filter(|outcome| !outcome.faults.is_empty()).count();
    let mean = |times: &[Duration]| times.iter().sum::<Duration>().checked_div(u32::try_from(times.len()).unwrap()).unwrap_or_default();
    let arrivals: Vec<Duration> = outcomes.iter().filter_map(|outcome| outcome.arrived_after).collect();
    let visits: Vec<Duration> = outcomes.iter().map(|outcome| outcome.took).collect();
    writeln!(
        report,
        "{}: {} pages, {} failed, in {:.0} s with {workers} at once; a page took {:.1} s on average, and reached the window {} ms after it was asked for",
        pass.name(),
        outcomes.len(),
        failed,
        elapsed.as_secs_f64(),
        mean(&visits).as_secs_f64(),
        mean(&arrivals).as_millis()
    )
    .unwrap();
    for outcome in outcomes {
        writeln!(
            report,
            "{} {}{}: {}{}",
            if outcome.faults.is_empty() { "passed" } else { "FAILED" },
            outcome.page.name(),
            outcome.from.map(|from| format!(" from {from:03X}")).unwrap_or_default(),
            if outcome.page.expectation.content { "content expected: " } else { "may look blank: " },
            outcome.page.expectation.why
        )
        .unwrap();
        for fault in &outcome.faults {
            writeln!(report, "    {fault}").unwrap();
        }
    }
    report
}

/// One pass over the channels in `NEOTELETEXT_EVERY_PAGE_CHANNELS`.
fn pass(pass: Pass) {
    let mut tools = vec![COMPOSITOR, SCREENSHOT];
    if pass == Pass::Reached {
        tools.push(TYPIST);
    }
    for tool in tools {
        assert!(installed(tool), "the test needs {tool}, which is not installed in {SEARCH_PATH}");
    }
    let root = std::env::var_os(CHANNELS_VARIABLE).map(PathBuf::from).unwrap_or_default();
    assert!(root.is_dir(), "{CHANNELS_VARIABLE} must name the folder of the channels' built folders (this file's documentation says how to make it)");
    let live = std::env::var(ADDRESS_VARIABLE).ok();
    let only = std::env::var(ONLY_VARIABLE).ok();
    let channels = every_channel(&root, only.as_deref(), live.is_some());
    let page_count: usize = channels.iter().map(|channel| channel.pages.len()).sum();
    assert!(page_count > 0, "no pages found in {} for {only:?}", root.display());
    let workers =
        if live.is_some() { 1 } else { std::env::var(WORKERS_VARIABLE).map_or(DEFAULT_WORKERS, |workers| workers.parse().expect("a number of workers")) };

    let output = std::env::var_os(OUTPUT_VARIABLE).map_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")), PathBuf::from);
    let folder = output.join(format!("every-page-{}", pass.name()));
    let _ = std::fs::remove_dir_all(&folder);
    let logs = folder.join("pages");
    std::fs::create_dir_all(&logs).unwrap();
    let fixture_folder = folder.join("fixture").join(FIXTURE);
    write_fixture(&fixture_folder);
    let fixture = format!("{}{FIXTURE}/", serve(&folder.join("fixture")));
    let (base, local) = match live {
        Some(address) => (if address.ends_with('/') { address } else { format!("{address}/") }, false),
        None => (serve(&root), true),
    };
    let programs = programs();
    println!(
        "every page {}: {page_count} pages of {} channels, {workers} at once, programs {}, channels at {base}",
        pass.name(),
        channels.len(),
        programs.display()
    );

    let started = Instant::now();
    // The first worker measures the panel before any page is visited.
    let first = Worker::start(&folder.join("worker-0"));
    let geometry = calibrate(&first, &programs, &fixture_folder, &fixture);
    let run = Arc::new(Run { pass, programs, base, local, geometry, logs: logs.clone(), paced: (!local).then(|| Mutex::new(Instant::now())) });
    // The opened pass shares out pages, the reached pass channels.
    let work: VecDeque<Channel> = match pass {
        Pass::Reached => channels.into_iter().collect(),
        Pass::Opened => channels
            .into_iter()
            .flat_map(|channel| channel.pages.into_iter().map(move |page| Channel { name: channel.name.clone(), start: channel.start, pages: vec![page] }))
            .collect(),
    };
    let workers = workers.clamp(1, work.len());
    let queue = Arc::new(Mutex::new(work));
    let (outcomes, results) = mpsc::channel::<Outcome>();
    let mut first = Some(first);
    let threads: Vec<_> = (0..workers)
        .map(|number| {
            let (queue, outcomes, first, run, folder) = (Arc::clone(&queue), outcomes.clone(), first.take(), Arc::clone(&run), folder.clone());
            std::thread::spawn(move || {
                let worker = first.unwrap_or_else(|| Worker::start(&folder.join(format!("worker-{number}"))));
                loop {
                    let Some(mut channel) = queue.lock().unwrap().pop_front() else { break };
                    let done = match run.pass {
                        Pass::Opened => vec![run.open(&worker, channel.pages.remove(0))],
                        Pass::Reached => run.reach(&worker, channel),
                    };
                    for outcome in done {
                        outcomes.send(outcome).unwrap();
                    }
                }
            })
        })
        .collect();
    drop(outcomes);
    let mut outcomes: Vec<Outcome> = results.iter().collect();
    for thread in threads {
        thread.join().expect("a worker finished");
    }
    let elapsed = started.elapsed();
    outcomes.sort_by(|one, other| (&one.page.channel, one.page.number).cmp(&(&other.page.channel, other.page.number)));

    let failed: Vec<&Outcome> = outcomes.iter().filter(|outcome| !outcome.faults.is_empty()).collect();
    let report = report(pass, &outcomes, elapsed, workers);
    std::fs::write(folder.join("report.txt"), &report).unwrap();
    println!("every page {}", report.lines().next().unwrap_or_default());
    std::io::stdout().flush().unwrap();
    assert!(
        failed.is_empty(),
        "{} of {} pages failed; each page's log is in {}, the report in {}:\n{}",
        failed.len(),
        outcomes.len(),
        logs.display(),
        folder.join("report.txt").display(),
        failed.iter().map(|outcome| format!("{}: {}", outcome.page.name(), outcome.faults.join("; "))).collect::<Vec<_>>().join("\n")
    );
}

/// REQ-8058 part 3: every page of every channel, each opened by its address
/// in a fresh browser.
#[test]
#[ignore = "needs a Linux host with sway, grim and PipeWire, and the channels' built folders named by NEOTELETEXT_EVERY_PAGE_CHANNELS; \
            the full gate's Linux stage runs it with --release (REQ-8058)"]
fn every_page_opens_in_a_fresh_browser() {
    pass(Pass::Opened);
}

/// REQ-8058 part 3: every page of every channel, reached in one tab from
/// its channel's start page as a viewer reaches it.
#[test]
#[ignore = "needs a Linux host with sway, grim, wtype and PipeWire, and the channels' built folders named by NEOTELETEXT_EVERY_PAGE_CHANNELS; \
            the full gate's Linux stage runs it with --release (REQ-8058)"]
fn every_page_is_reached_from_its_channels_start_page() {
    pass(Pass::Reached);
}
