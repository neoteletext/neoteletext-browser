//! The core and interface pipe's tests: every message round trips, and
//! what either side may not send, or sends malformed, is refused.

use interface_core::browser::{CertificateProblem, StripState, TabInfo};
use interface_core::canvas::PageKey;
use interface_core::channel::{Channel, PageInfo, Status};

use super::kinds::{
    KIND_CELL, KIND_FRAME, KIND_FROM, KIND_GO_TO, KIND_HISTORY, KIND_HISTORY_VIEW, KIND_MUTE_ALL, KIND_NAVIGATE, KIND_NEW_WINDOW, KIND_PAGE, KIND_STRIP,
    KIND_TAB_TO_WINDOW, KIND_TABS, KIND_TARGET, KIND_VISIBLE,
};
use super::*;
#[cfg(not(feature = "links"))]
use crate::decoder;
use crate::{MAX_IDENTITY, MAX_PAYLOAD, NEW_WINDOW, ProtocolError, clean, fetcher};

const KEY: PageKey = PageKey { channel: 7, page: 0x123 };

fn strip() -> StripState {
    StripState {
        address: "https://example.invalid/".into(),
        identity: "example.invalid".into(),
        encrypted: true,
        back: true,
        forward: false,
        bookmarked: true,
        local: false,
        built_in: false,
        private: true,
        notice: "Proxy changed to socks5://127.0.0.1:1080".into(),
        refused: Some(CertificateProblem::Revoked),
        denied: Some(interface_core::browser::Denied::NotFound),
        failed: Some(interface_core::browser::Failed::Page(Some(500))),
        navigating: false,
        redirecting: "https://elsewhere.invalid/teletext/".into(),
        known: interface_core::viewer_state::Known::Visit,
        can_remember: true,
        keep_offer: true,
    }
}

/// neoteletext-common's REQ-1661 item 3: an address of RFC 9110's 8,000
/// octets crosses every pipe that carries one whole, and every tab of a
/// window fits one message with its tip's address cut.
#[test]
fn an_address_of_8000_octets_crosses_the_pipes() {
    let longest = format!("https://a.example/{}", "a".repeat(8_000 - "https://a.example/".len()));
    let long_strip = StripState { address: longest.clone(), redirecting: longest.clone(), ..strip() };
    let tip = "a".repeat(library::MAX_SHOWN_ADDRESS);
    let tabs = (0..crate::MAX_TABS)
        .map(|_| TabInfo {
            title: "t".repeat(crate::MAX_TAB_TITLE),
            colour: 0,
            channel: 1,
            muted: false,
            private: false,
            costly: false,
            address: tip.clone(),
            page: None,
            subpage: None,
            page_title: String::new(),
        })
        .collect();
    for message in [ToInterface::Strip(long_strip), ToInterface::Tabs { tabs, active: 0 }] {
        let mut bytes = Vec::new();
        write_to_interface(&mut bytes, &message).unwrap();
        assert_eq!(read_from_core(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
    for message in [ToCore::Navigate(longest.clone()), ToCore::Suggest(longest.clone())] {
        let mut bytes = Vec::new();
        write_to_core(&mut bytes, &message).unwrap();
        assert_eq!(read_from_interface(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
    for message in [fetcher::FromFetcher::Redirected(longest.clone()), fetcher::FromFetcher::ProgramRedirect(longest.clone())] {
        let mut bytes = Vec::new();
        fetcher::write_to_core(&mut bytes, &message).unwrap();
        assert_eq!(fetcher::read_from_fetcher(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
}

/// Decision 83: a refused certificate's kind is one of seven codes;
/// any other is a broken message.
#[test]
fn a_certificate_problem_is_held_to_its_codes() {
    for problem in CertificateProblem::ALL {
        assert_eq!(problem_of(problem_code(problem)), Some(problem));
    }
    assert_eq!(problem_of(0), None);
    assert_eq!(problem_of(8), None);
    let mut bytes = Vec::new();
    write_to_interface(&mut bytes, &ToInterface::Strip(strip())).unwrap();
    // The high byte of the failed tab's status, before the viewer state
    // byte the strip ends with, out of bounds.
    let high = bytes.len() - 3;
    bytes[high] = 0xFF;
    assert!(read_from_core(&mut bytes.as_slice()).is_err());
}

/// VS-114: the strip's viewer state byte names what the channel knows and
/// two flags; any other bit is a broken message.
#[test]
fn the_strips_viewer_state_is_held_to_its_bits() {
    let mut bytes = Vec::new();
    write_to_interface(&mut bytes, &ToInterface::Strip(strip())).unwrap();
    let last = bytes.len() - 1;
    for bad in [3, 0x10, 0x80] {
        bytes[last] = bad;
        assert!(read_from_core(&mut bytes.as_slice()).is_err(), "{bad:#x}");
    }
}

fn channel() -> Channel {
    let mut channel = Channel::empty();
    channel.channel = 9;
    channel.title = "Example".into();
    channel.banks[0] = "News".into();
    channel.pages[0] = Some(PageInfo { title: "Front page".into(), status: Status::Loaded, subpages: 0 });
    channel.pages[799] = Some(PageInfo { title: "Clock".into(), status: Status::Available, subpages: 0 });
    channel
}

/// Decision 72: window 0 is a new window's, never one's own; a tab's
/// places are held to the strip's bound.
#[test]
fn window_messages_are_held_to_their_bounds() {
    assert!(write_to_core(&mut Vec::new(), &ToCore::From(NEW_WINDOW)).is_err());
    assert!(write_to_interface(&mut Vec::new(), &ToInterface::OpenWindow { window: NEW_WINDOW, geometry: None }).is_err());
    assert!(write_to_core(&mut Vec::new(), &ToCore::TabToWindow { tab: 64, window: 1, index: 0 }).is_err());
    let refused = |bytes: &[u8]| read_from_interface(&mut &bytes[..]).is_err();
    assert!(refused(&[KIND_FROM, 0, 0, 0, 4, 0, 0, 0, 0]), "From window 0");
    assert!(refused(&[KIND_NEW_WINDOW, 0, 0, 0, 1, 2]), "a flag of 2");
    assert!(refused(&[KIND_TAB_TO_WINDOW, 0, 0, 0, 6, 0, 0, 0, 0, 1, 65]), "a place past the strip");
    let refused = |bytes: &[u8]| read_from_core(&mut &bytes[..]).is_err();
    assert!(refused(&[KIND_TARGET, 0, 0, 0, 4, 0, 0, 0, 0]), "Target window 0");
}

/// Decision 112 item 4: the open page's sub-page count and place are
/// 16-bit, to the standard's 8,190 sub-pages a page; 8,191 is refused
/// both ways, and so is a sub-page list's count or a range past it.
#[test]
fn sub_page_counts_and_places_reach_the_standards_maximum() {
    use interface_core::controls::PageControls;
    let most = PageControls { channel: 9, page: Some(0x302), subpages: 8_190, chosen: Some(8_189), subcode: 0x3F7E, ..PageControls::default() };
    let mut bytes = Vec::new();
    write_to_interface(&mut bytes, &ToInterface::PageControls(most)).unwrap();
    assert_eq!(read_from_core(&mut bytes.as_slice()).unwrap(), Some(ToInterface::PageControls(most)));
    assert!(write_to_interface(&mut Vec::new(), &ToInterface::PageControls(PageControls { subpages: 8_191, chosen: None, ..most })).is_err());
    // The count follows the kind, the length, the flags, the channel, the
    // page and the Fastext keys.
    let count = 1 + 4 + 1 + 4 + 2 + 1;
    bytes[count..count + 2].copy_from_slice(&8_191_u16.to_be_bytes());
    assert!(matches!(read_from_core(&mut bytes.as_slice()), Err(ProtocolError::BadValue("sub-pages"))));
    assert!(write_to_interface(&mut Vec::new(), &ToInterface::SubPageCount { channel: 1, page: 0x210, count: 8_191 }).is_err());
    let mut bytes = Vec::new();
    write_to_interface(&mut bytes, &ToInterface::SubPageCount { channel: 1, page: 0x210, count: 8_190 }).unwrap();
    let count = 1 + 4 + 4 + 2;
    bytes[count..count + 2].copy_from_slice(&8_191_u16.to_be_bytes());
    assert!(read_from_core(&mut bytes.as_slice()).is_err(), "a count of 8,191 read");
    let range = crate::subpages::SubPageRange { first: 0, count: 65 };
    assert!(write_to_core(&mut Vec::new(), &ToCore::SubPageRows { channel: 9, page: 0x210, range, request: 1 }).is_err(), "more rows than a message carries");
}

#[test]
#[allow(clippy::too_many_lines, reason = "one list of every message")]
fn every_message_to_the_interface_round_trips() {
    for message in [
        ToInterface::Sounding(vec![3, 7]),
        ToInterface::Tabs {
            tabs: vec![
                TabInfo {
                    title: "news".into(),
                    colour: 1,
                    channel: 3,
                    muted: false,
                    private: false,
                    costly: false,
                    address: "https://news.invalid/channel".into(),
                    page: None,
                    subpage: None,
                    page_title: String::new(),
                },
                TabInfo {
                    title: "sport".into(),
                    colour: 7,
                    channel: 9,
                    muted: true,
                    private: true,
                    costly: true,
                    address: String::new(),
                    page: None,
                    subpage: None,
                    page_title: String::new(),
                },
            ],
            active: 1,
        },
        ToInterface::Strip(strip()),
        ToInterface::Channel(channel()),
        ToInterface::PictureStatus(interface_core::picture::PictureStatus { converted: true, text: "Level 3.5: 31 colours".into() }),
        ToInterface::PictureTargets {
            key: PageKey { channel: 9, page: 0x100 },
            targets: vec![
                crate::regis::PictureTarget { number: 3, x: 0, y: 0, width: 800, height: 1, link: true },
                crate::regis::PictureTarget { number: 1, x: 470, y: 490, width: 10, height: 10, link: false },
            ],
        },
        ToInterface::Page { channel: 9, page: 0x899, title: "Clock".into() },
        ToInterface::SubPageCount { channel: 9, page: 0x210, count: 8_190 },
        ToInterface::SubPageRows {
            channel: 9,
            page: 0x210,
            request: 0xFFFF,
            rows: crate::subpages::SubPageRows { count: 8_190, first: 8_188, rows: vec![(0x3F7D, "Story 1/2".into()), (0x3F7E, "Comments".into())] },
        },
        ToInterface::Updated { channel: 9, page: 0x302 },
        ToInterface::Show(KEY),
        ToInterface::ShowWall(9),
        ToInterface::ShowContents(9),
        ToInterface::Raise,
        ToInterface::Frame { key: KEY, version: 3, image: vec![1, 2, 3] },
        ToInterface::Regis {
            key: KEY,
            picture: crate::regis::RegisPicture {
                commits: 7,
                work: 709_728,
                language: crate::regis::PictureLanguage::Regis,
                palette: [[9; 3]; crate::regis::REGIS_COLOURS],
                number: 4,
                base: 0,
                area: crate::regis::RegisArea::first_band(crate::regis::PictureLanguage::Regis),
                packed: vec![0x3A; crate::regis::MAX_PART_PACKED],
            },
        },
        ToInterface::Settings(settings::SettingsView {
            home: "neoteletext:home".into(),
            sound: false,
            volume: 30,
            proxy: settings::ProxyView::None,
            restore_session: true,
            channels_may_know: true,
            aspect: false,
            wheel_inverted: true,
            regis_contain: true,
            paint_gradually: true,
            share_connections: true,
            tab_pictures: true,
            regis_font: String::new(),
            naplps_font: String::new(),
            refusal: None,
            loopback_exemption: None,
            proxy_address: None,
        }),
        ToInterface::Update(settings::UpdateView { version: "0.1.0".into(), status: "NeoTeletext is up to date".into(), offer: None, checking: true }),
        ToInterface::LocalAccess("Local network access on: this computer, 2 addresses, 1 range; page loads: 4 addresses".into()),
        ToInterface::Known(viewer_state::KnownView { query: "news".into(), total: 0, ..viewer_state::KnownView::default() }),
        ToInterface::PageControls(interface_core::controls::PageControls {
            channel: 9,
            page: Some(0x302),
            fastext: [true, false, true, false, true],
            reveal: true,
            hold: false,
            mix: true,
            subpages: 8_190,
            chosen: Some(8_189),
            subcode: 0x3F7E,
            downloaded: 0x0123_4567_89AB_CDEF,
            rotation: interface_core::controls::Rotation::Never,
        }),
        ToInterface::PageControls(interface_core::controls::PageControls::default()),
        ToInterface::Remote(settings::RemotePlace { mode: settings::RemoteMode::Floating, x: 800, y: 120 }),
        ToInterface::Target(2),
        ToInterface::OpenWindow { window: 3, geometry: None },
        ToInterface::OpenWindow { window: 4, geometry: Some(library::WindowGeometry { x: -40, y: 30, width: 900, height: 700, maximised: false }) },
        ToInterface::CloseWindow(3),
        ToInterface::History(library::HistoryView { query: "news".into(), total: 0, ..library::HistoryView::default() }),
        ToInterface::Suggestions(library::Suggestions { text: "n".into(), inline: "news.example".into(), rows: Vec::new() }),
        ToInterface::TabList(library::TabList { forward: true, entries: Vec::new(), chapters: Vec::new() }),
        ToInterface::Bookmarks(library::BookmarksView::default()),
        ToInterface::Star(library::StarView { open: true, ..library::StarView::default() }),
        ToInterface::Bar(library::BarView { shown: true, ..library::BarView::default() }),
        ToInterface::Recording(console::RecordingView {
            state: console::RecordingState::Paused,
            bytes: 70_000_000_000,
            name: "2026-11-16T02-10-11Z-app.neottx.com.ntrec".into(),
        }),
        ToInterface::Console(console::ConsoleUpdate {
            stats: None,
            channel: 2,
            replace: false,
            entries: vec![console::ConsoleEntry { tab: console::ConsoleTab::Log, level: console::Level::Warning, at_ms: 5, text: "x".into() }],
        }),
        ToInterface::Source(crate::source::SourceUpdate {
            channel: 2,
            page: 0x100,
            replace: true,
            lines: vec![crate::source::SourceLine { kind: crate::source::SourceKind::Heading, text: "Rows".into() }],
        }),
        ToInterface::Close,
    ] {
        let mut bytes = Vec::new();
        write_to_interface(&mut bytes, &message).unwrap();
        assert_eq!(read_from_core(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
}

#[test]
fn every_intent_round_trips() {
    for message in [
        ToCore::Visible(vec![KEY]),
        // REQ-6377: the pointer on a ReGIS picture, on it and off it.
        ToCore::RegisPointer(crate::regis::RegisPointer { key: KEY, at: Some((799, 479)), pressed: true, finger: false, span: 1 }),
        ToCore::RegisPointer(crate::regis::RegisPointer { key: KEY, at: Some((0, 0)), pressed: false, finger: true, span: 1 }),
        ToCore::RegisPointer(crate::regis::RegisPointer { key: KEY, at: None, pressed: false, finger: false, span: 1 }),
        // Renderer parity PAR-30: the keyboard on a picture's targets.
        ToCore::PictureFocus { key: KEY, target: 12 },
        ToCore::PictureFocus { key: KEY, target: 0 },
        ToCore::PictureFollow { key: KEY, target: 65_535 },
        ToCore::Cell { key: KEY, version: 7, column: 39, row: 24 },
        ToCore::SelectTab(3),
        ToCore::CloseTab(0),
        ToCore::MoveTab { from: 3, to: 0 },
        ToCore::From(2),
        ToCore::NewWindow { private: false },
        ToCore::NewWindow { private: true },
        ToCore::TabToWindow { tab: 1, window: NEW_WINDOW, index: 0 },
        ToCore::TabToWindow { tab: 0, window: 7, index: 64 },
        ToCore::CloseWindow,
        ToCore::NewTab,
        ToCore::OpenFile { kind: OpenKind::Folder, parent: "x11:4a".into() },
        ToCore::OpenFile { kind: OpenKind::Picture, parent: String::new() },
        ToCore::OpenFile { kind: OpenKind::SavePictureTti, parent: String::new() },
        ToCore::OpenFile { kind: OpenKind::SavePictureT42, parent: String::new() },
        ToCore::OpenFile { kind: OpenKind::SavePictureRegis, parent: String::new() },
        ToCore::OpenFile { kind: OpenKind::SavePictureNaplps, parent: String::new() },
        ToCore::OpenFile { kind: OpenKind::RegisFont, parent: String::new() },
        ToCore::OpenFile { kind: OpenKind::NaplpsFont, parent: String::new() },
        ToCore::Picture(interface_core::picture::PictureChoice { level: 1, fit: 2, align: 0, background: 4, hold_mosaics: false }),
        ToCore::Dropped { files: vec!["/a/b.tti".into(), "/c.t42".into()], place: DropPlace::Before(3), left_out: 0 },
        ToCore::Dropped { files: Vec::new(), place: DropPlace::NewTabs, left_out: 7 },
        ToCore::FromSystem(vec!["file:///a.tti".into(), "neottx://https://a.example/".into()]),
        ToCore::Navigate("sport.invalid".into()),
        ToCore::Back,
        ToCore::Forward,
        ToCore::Bookmark,
        ToCore::Home,
        ToCore::Reload,
        ToCore::PageControl(interface_core::controls::PageControl::Fastext(interface_core::controls::FastextKey::Index)),
        ToCore::PageControl(interface_core::controls::PageControl::SubPage(false)),
        ToCore::PageControl(interface_core::controls::PageControl::Latest),
        ToCore::PageControl(interface_core::controls::PageControl::SubPageOf { channel: 9, page: 0x210, subcode: 3 }),
        ToCore::SubPageRows { channel: 9, page: 0x210, range: crate::subpages::SubPageRange { first: 8_000, count: 64 }, request: 0xFFFF },
        ToCore::Drawn,
        ToCore::FramePhase(crate::rules::FramePhase { period_us: crate::rules::LEAST_REFRESH_MICROSECONDS, next_in_us: 0 }),
        ToCore::FramePhase(crate::rules::FramePhase {
            period_us: crate::rules::MOST_REFRESH_MICROSECONDS,
            next_in_us: crate::rules::MOST_REFRESH_MICROSECONDS - 1,
        }),
        ToCore::InstallUpdate,
        ToCore::ChangeSetting(settings::SettingChange::Volume(40)),
        ToCore::Console(true),
        ToCore::ViewSource(true),
        ToCore::ViewSource(false),
        ToCore::Recording(console::RecordingRequest::Stop),
        ToCore::History(library::HistoryRequest::Clear(library::ClearRange::All)),
        ToCore::Bookmarks(library::BookmarkRequest::Undo),
        ToCore::Star(library::StarRequest::Done),
        ToCore::Bar(library::BarRequest::Show(true)),
        ToCore::Suggest("news".into()),
        ToCore::Suggestion { number: 4, new_tab: true },
        ToCore::TabList(false),
        ToCore::GoTo { forward: true, steps: 15 },
        ToCore::NewPrivateTab,
        ToCore::Window(library::WindowGeometry { x: 10, y: 20, width: 1440, height: 900, maximised: false }),
        ToCore::Known(viewer_state::KnownRequest::Block { number: 3, blocked: true }),
        ToCore::Known(viewer_state::KnownRequest::RememberActive(true)),
    ] {
        let mut bytes = Vec::new();
        write_to_core(&mut bytes, &message).unwrap();
        assert_eq!(read_from_interface(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
}

#[test]
fn neither_side_accepts_the_other_sides_kinds() {
    // An interface sending the trusted strip's state to the trusted core.
    let mut bytes = Vec::new();
    write_to_interface(&mut bytes, &ToInterface::Strip(strip())).unwrap();
    assert!(matches!(read_from_interface(&mut bytes.as_slice()), Err(ProtocolError::UnknownKind(KIND_STRIP))));
    bytes.clear();
    write_to_core(&mut bytes, &ToCore::Navigate("x".into())).unwrap();
    assert!(matches!(read_from_core(&mut bytes.as_slice()), Err(ProtocolError::UnknownKind(KIND_NAVIGATE))));
    // The interface sending history as if it were the trusted core's.
    bytes.clear();
    write_to_interface(&mut bytes, &ToInterface::History(library::HistoryView::default())).unwrap();
    assert!(matches!(read_from_interface(&mut bytes.as_slice()), Err(ProtocolError::UnknownKind(KIND_HISTORY_VIEW))));
    bytes.clear();
    write_to_core(&mut bytes, &ToCore::History(library::HistoryRequest::Panel(true))).unwrap();
    assert!(matches!(read_from_core(&mut bytes.as_slice()), Err(ProtocolError::UnknownKind(KIND_HISTORY))));
    // Steps a list never offers.
    assert!(write_to_core(&mut Vec::new(), &ToCore::GoTo { forward: false, steps: 0 }).is_err());
    let beyond = u8::try_from(library::MAX_STEPS + 1).unwrap();
    assert!(read_from_interface(&mut [KIND_GO_TO, 0, 0, 0, 2, 0, beyond].as_slice()).is_err());
}

#[test]
fn oversized_and_malformed_payloads_are_refused() {
    let mut bytes = vec![KIND_FRAME];
    bytes.extend_from_slice(&u32::try_from(MAX_PAYLOAD + 1).unwrap().to_be_bytes());
    assert!(matches!(read_from_core(&mut bytes.as_slice()), Err(ProtocolError::TooLong(_))));
    // A cell outside the 40 by 25 page.
    let mut bytes = vec![KIND_CELL, 0, 0, 0, 12, 0, 0, 0, 7, 0x01, 0x23, 0, 0, 0, 1, 40, 0];
    assert!(matches!(read_from_interface(&mut bytes.as_slice()), Err(ProtocolError::BadValue("cell outside the page"))));
    // A page count larger than the payload holds.
    bytes = vec![KIND_VISIBLE, 0, 0, 0, 2, 0, 1];
    assert!(matches!(read_from_interface(&mut bytes.as_slice()), Err(ProtocolError::BadValue("payload ends early"))));
    // Trailing bytes.
    bytes = vec![KIND_VISIBLE, 0, 0, 0, 3, 0, 0, 9];
    assert!(matches!(read_from_interface(&mut bytes.as_slice()), Err(ProtocolError::BadValue("payload longer than its fields"))));
    // A page number outside 100 to 8FF.
    bytes = vec![KIND_VISIBLE, 0, 0, 0, 8, 0, 1, 0, 0, 0, 1, 0x09, 0x00];
    assert!(matches!(read_from_interface(&mut bytes.as_slice()), Err(ProtocolError::BadValue("page number"))));
    // A new page with a hexadecimal number, and unknown strip flags.
    bytes = vec![KIND_PAGE, 0, 0, 0, 8, 0, 0, 0, 9, 0x1A, 0x00, 0, 0];
    assert!(matches!(read_from_core(&mut bytes.as_slice()), Err(ProtocolError::BadValue("page number"))));
    bytes = vec![KIND_STRIP, 0, 0, 0, 7, 0x80, 0, 0, 0, 0, 0, 0];
    assert!(matches!(read_from_core(&mut bytes.as_slice()), Err(ProtocolError::BadValue("strip flags"))));
    // A tab colour the interface has no colour for.
    bytes = vec![KIND_TABS, 0, 0, 0, 10, 0, 1, 8, 0, 0, 0, 1, 0, 0, 0];
    assert!(matches!(read_from_core(&mut bytes.as_slice()), Err(ProtocolError::BadValue("tab colour"))));
    // Unknown tab flags, and a mute that is neither on nor off.
    bytes = vec![KIND_TABS, 0, 0, 0, 10, 0, 1, 0, 0, 0, 0, 1, 8, 0, 0];
    assert!(matches!(read_from_core(&mut bytes.as_slice()), Err(ProtocolError::BadValue("tab flags"))));
    bytes = vec![KIND_MUTE_ALL, 0, 0, 0, 1, 2];
    assert!(matches!(read_from_interface(&mut bytes.as_slice()), Err(ProtocolError::BadValue("mute"))));
}

/// With hyperlinks compiled out, no side accepts their kinds.
#[cfg(not(feature = "links"))]
#[test]
fn with_links_compiled_out_their_kinds_are_refused() {
    // `links.rs`'s kinds from the trusted core: 14 between them is
    // `KIND_SHOW`, which every build reads (`interface/kinds.rs`).
    for kind in [11, 12, 13, 15] {
        let bytes = [kind, 0, 0, 0, 0];
        assert!(matches!(read_from_core(&mut bytes.as_slice()), Err(ProtocolError::UnknownKind(refused)) if refused == kind));
    }
    #[cfg(not(feature = "interaction"))]
    for kind in [26, 27] {
        let bytes = [kind, 0, 0, 0, 0];
        assert!(matches!(read_from_interface(&mut bytes.as_slice()), Err(ProtocolError::UnknownKind(refused)) if refused == kind));
    }
    // `links.rs`'s kinds from the interface, the look under the pointer
    // (95) among them.
    for kind in [24, 25, 36, 37, 95] {
        let bytes = [kind, 0, 0, 0, 0];
        assert!(matches!(read_from_interface(&mut bytes.as_slice()), Err(ProtocolError::UnknownKind(refused)) if refused == kind));
    }
    let bytes = [68, 0, 0, 0, 0];
    assert!(matches!(decoder::read_from_decoder(&mut bytes.as_slice()), Err(ProtocolError::UnknownKind(68))));
    let bytes = [83, 0, 0, 0, 0];
    assert!(matches!(fetcher::read_from_fetcher(&mut bytes.as_slice()), Err(ProtocolError::UnknownKind(83))));
}

#[test]
fn a_page_listed_twice_is_refused() {
    let mut bytes = Vec::new();
    write_to_interface(&mut bytes, &ToInterface::Channel(channel())).unwrap();
    // Make the second entry's page number (899) equal the first's (100).
    let second = bytes.windows(2).rposition(|pair| pair == [0x08, 0x99]).unwrap();
    bytes[second] = 0x01;
    bytes[second + 1] = 0x00;
    assert!(matches!(read_from_core(&mut bytes.as_slice()), Err(ProtocolError::BadValue("page listed twice"))));
}

#[test]
fn text_is_cleaned_before_sending_and_checked_on_arrival() {
    let hostile = "exa\u{202E}moc.\u{200B}elpmaxe\u{0007}";
    assert_eq!(clean(hostile, MAX_IDENTITY), "examoc.elpmaxe");
    assert_eq!(clean("ééé", 5), "éé", "cut on a character boundary");
    let mut bytes = Vec::new();
    let strip = ToInterface::Strip(StripState { identity: hostile.into(), ..StripState::default() });
    assert!(matches!(write_to_interface(&mut bytes, &strip), Err(ProtocolError::BadValue("text not cleaned"))));
    // Written by hand, as a faulty sender would, it is still refused.
    let identity = hostile.as_bytes();
    let mut payload = vec![0];
    payload.extend_from_slice(&u16::try_from(identity.len()).unwrap().to_be_bytes());
    payload.extend_from_slice(identity);
    payload.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    let mut bytes = vec![KIND_STRIP];
    bytes.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(&payload);
    assert!(matches!(read_from_core(&mut bytes.as_slice()), Err(ProtocolError::BadValue("text not cleaned"))));
}

/// Finding F-29: a page key's number is a page as the decoder takes it,
/// refused where it arrives, not by the decoder after the trusted core
/// sent it on. REQ-300: a page with a hexadecimal digit such as 1A0, which
/// a link reaches, is one; a number the standard reserves is not.
#[test]
fn a_page_key_names_a_channel_page_hexadecimal_included() {
    let opened = |page: u16| {
        let mut bytes = Vec::new();
        write_to_core(&mut bytes, &ToCore::Opened(Some(PageKey { channel: 7, page }))).unwrap();
        read_from_interface(&mut bytes.as_slice())
    };
    for page in [0x899, 0x1A0, 0x10F, 0x8FC] {
        assert_eq!(opened(page).unwrap(), Some(ToCore::Opened(Some(PageKey { channel: 7, page }))), "{page:X}");
    }
    for page in [0x8FF, 0x1FE, 0x1F0, 0x0FF, 0x900] {
        assert!(opened(page).is_err(), "{page:X}");
    }
}

/// REQ-1386: the phone panel's three values go and come back as what they
/// are, and a fourth is refused, so an interface can ask for a PIN and for
/// nothing else under the panel's kind.
#[cfg(feature = "phone-keyboard")]
#[test]
fn the_phone_panel_carries_a_request_for_a_pin_and_nothing_more() {
    use crate::keyboard::KIND_PHONE_PANEL;
    for message in [ToCore::PhonePanel(false), ToCore::PhonePanel(true), ToCore::PhonePin, ToCore::PhoneFinish] {
        let mut bytes = Vec::new();
        write_to_core(&mut bytes, &message).unwrap();
        assert_eq!(read_from_interface(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &ToCore::PhonePin).unwrap();
    let value = bytes.len() - 1;
    bytes[value] = 3;
    assert!(read_from_interface(&mut bytes.as_slice()).is_err(), "kind {KIND_PHONE_PANEL} with a value it does not have");
}

/// REQ-6377 item 2: the interface is not trusted to say a pixel no picture
/// has, nor a flag the pointer has not. Both languages' pictures are
/// 960 by 540 (DEC-7716 item 11), so the last pixel is the picture's
/// bottom right corner.
#[test]
fn a_regis_pointer_outside_the_picture_is_refused() {
    let written = |pointer: crate::regis::RegisPointer| {
        let mut bytes = Vec::new();
        write_to_core(&mut bytes, &ToCore::RegisPointer(pointer)).unwrap();
        bytes
    };
    let (width, height) = (interface_core::canvas::PICTURE_WIDTH, interface_core::canvas::PICTURE_HEIGHT);
    let good = crate::regis::RegisPointer { key: KEY, at: Some((width - 1, height - 1)), pressed: false, finger: false, span: 1 };
    assert!(read_from_interface(&mut written(good).as_slice()).is_ok());
    for at in [(width, 0), (0, height), (u16::MAX, u16::MAX)] {
        let bytes = written(crate::regis::RegisPointer { at: Some(at), ..good });
        assert!(read_from_interface(&mut bytes.as_slice()).is_err(), "{at:?}");
    }
    // A span of no pixels (PAR-29).
    assert!(read_from_interface(&mut written(crate::regis::RegisPointer { span: 0, ..good }).as_slice()).is_err(), "a span of none");
    assert!(read_from_interface(&mut written(crate::regis::RegisPointer { span: 8, ..good }).as_slice()).is_ok());
    // A flag bit that means nothing: the byte after the page's key, before
    // the place and the span.
    let mut flagged = written(good);
    let flags = flagged.len() - 6;
    flagged[flags] |= 0x80;
    assert!(read_from_interface(&mut flagged.as_slice()).is_err());
}

/// REQ-6374: whether a drawing is under the pointer goes to the interface
/// and reads back.
#[test]
fn whether_a_drawing_is_under_the_pointer_round_trips() {
    for over in [true, false] {
        let message = ToInterface::RegisOver { key: KEY, over };
        let mut bytes = Vec::new();
        write_to_interface(&mut bytes, &message).unwrap();
        assert_eq!(read_from_core(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
}

/// Renderer parity PAR-30: a picture target names a drawing and a
/// rectangle of at least a pixel inside the largest picture; any other is
/// refused when written.
#[test]
fn a_picture_target_is_held_to_the_picture() {
    use crate::regis::PictureTarget;
    let key = PageKey { channel: 9, page: 0x100 };
    let (width, height) = (interface_core::canvas::PICTURE_WIDTH, interface_core::canvas::PICTURE_HEIGHT);
    let good = PictureTarget { number: 1, x: width - 1, y: 0, width: 1, height, link: false };
    let write = |target: PictureTarget| write_to_interface(&mut Vec::new(), &ToInterface::PictureTargets { key, targets: vec![target] });
    assert!(write(good).is_ok());
    for bad in [
        PictureTarget { number: 0, ..good },
        PictureTarget { width: 0, ..good },
        PictureTarget { width: 2, ..good },
        PictureTarget { height: height + 1, ..good },
    ] {
        assert!(write(bad).is_err(), "{bad:?}");
    }
    let many = vec![good; crate::regis::MAX_PICK_ORIGINS + 1];
    assert!(write_to_interface(&mut Vec::new(), &ToInterface::PictureTargets { key, targets: many }).is_err());
}

fn tab(page: Option<u16>, subpage: Option<u16>, page_title: &str) -> TabInfo {
    TabInfo {
        title: "news".into(),
        colour: 1,
        channel: 3,
        muted: false,
        private: false,
        costly: false,
        address: "https://news.invalid/".into(),
        page,
        subpage,
        page_title: page_title.into(),
    }
}

/// REQ-6887 item 1: a tab's page, sub-page and page title round trip, at
/// the title's bound; an over-long title, a sub-page without a page, a
/// page that is no display page and a sub-page of 3F80 are refused.
#[test]
fn tab_info_round_trips_its_page_and_title() {
    let longest = "T".repeat(crate::MAX_TITLE);
    for tabs in [
        vec![tab(Some(0x100), None, "Headlines"), tab(Some(0x302), Some(0x0001), &longest), tab(None, None, "")],
        vec![tab(Some(0x899), Some(0x3F7E), "Clock")],
    ] {
        let message = ToInterface::Tabs { tabs, active: 0 };
        let mut bytes = Vec::new();
        write_to_interface(&mut bytes, &message).unwrap();
        assert_eq!(read_from_core(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
    let refused = |tab: TabInfo| write_to_interface(&mut Vec::new(), &ToInterface::Tabs { tabs: vec![tab], active: 0 }).is_err();
    assert!(refused(tab(Some(0x100), None, &"T".repeat(crate::MAX_TITLE + 1))), "an over-long page title");
    assert!(refused(tab(None, Some(1), "")), "a sub-page without a page");
    assert!(refused(tab(Some(0x0FF), None, "")), "no display page");
    assert!(refused(tab(Some(0x100), Some(0x3F80), "")), "no sub-code");
    // On the wire: a sub-page with no page, written by hand, is refused.
    let mut bytes = Vec::new();
    write_to_interface(&mut bytes, &ToInterface::Tabs { tabs: vec![tab(None, None, "")], active: 0 }).unwrap();
    let place = bytes.len() - 2 - 2;
    bytes[place] = 0;
    bytes[place + 1] = 1;
    assert!(read_from_core(&mut bytes.as_slice()).is_err());
}

/// REQ-6883: the thumbnails request and a thumbnail round trip at their
/// bounds; more than `MAX_TABS` channels, a thumbnail of 3F7F, of no
/// display page or of a part of a ReGIS picture, and an image of no kind
/// are refused.
#[test]
fn thumbnails_and_thumbnail_round_trip_within_their_bounds() {
    let channels: Vec<u32> = (1..=u32::try_from(crate::MAX_TABS).unwrap()).collect();
    for message in [ToCore::Thumbnails(Vec::new()), ToCore::Thumbnails(vec![7, 3]), ToCore::Thumbnails(channels.clone())] {
        let mut bytes = Vec::new();
        write_to_core(&mut bytes, &message).unwrap();
        assert_eq!(read_from_interface(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
    let mut too_many = channels;
    too_many.push(99);
    assert!(write_to_core(&mut Vec::new(), &ToCore::Thumbnails(too_many)).is_err());
    let picture = crate::regis::RegisPicture {
        commits: 1,
        work: 1,
        language: crate::regis::PictureLanguage::Regis,
        palette: [[9; 3]; crate::regis::REGIS_COLOURS],
        number: 1,
        base: 0,
        area: crate::regis::RegisArea::whole(crate::regis::PictureLanguage::Regis),
        packed: vec![0x3A; crate::regis::PICTURE_PACKED],
    };
    for message in [
        ToInterface::Thumbnail { channel: 3, page: 0x100, sub: 0, image: ThumbnailImage::Frame(vec![1, 2, 3]) },
        ToInterface::Thumbnail { channel: 3, page: 0x302, sub: 0x3F7E, image: ThumbnailImage::Regis(picture.clone()) },
    ] {
        let mut bytes = Vec::new();
        write_to_interface(&mut bytes, &message).unwrap();
        assert_eq!(read_from_core(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
    let refused =
        |page: u16, sub: u16, image: ThumbnailImage| write_to_interface(&mut Vec::new(), &ToInterface::Thumbnail { channel: 3, page, sub, image }).is_err();
    assert!(refused(0x100, 0x3F7F, ThumbnailImage::Frame(vec![1])));
    assert!(refused(0x0FF, 0, ThumbnailImage::Frame(vec![1])));
    assert!(refused(0x100, 0, ThumbnailImage::Regis(crate::regis::RegisPicture { base: 1, ..picture })));
    let mut bytes = Vec::new();
    write_to_interface(&mut bytes, &ToInterface::Thumbnail { channel: 3, page: 0x100, sub: 0, image: ThumbnailImage::Frame(vec![1]) }).unwrap();
    // The image's kind byte follows the frame header, the channel, the
    // page and the sub-page.
    bytes[5 + 4 + 2 + 2] = 7;
    assert!(read_from_core(&mut bytes.as_slice()).is_err());
    // The interface may not send a thumbnail, nor the trusted core the
    // request.
    let mut bytes = Vec::new();
    write_to_interface(&mut bytes, &ToInterface::Thumbnail { channel: 3, page: 0x100, sub: 0, image: ThumbnailImage::Frame(vec![1]) }).unwrap();
    assert!(read_from_interface(&mut bytes.as_slice()).is_err());
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &ToCore::Thumbnails(vec![1])).unwrap();
    assert!(read_from_core(&mut bytes.as_slice()).is_err());
}

/// REQ-7164: the strip carries whether its tab is going to another channel,
/// both ways, and a byte other than the two it may be is a broken message.
#[test]
fn the_strip_carries_navigating_and_refuses_any_other_byte() {
    for navigating in [false, true] {
        let sent = StripState { navigating, ..strip() };
        let mut bytes = Vec::new();
        write_to_interface(&mut bytes, &ToInterface::Strip(sent.clone())).unwrap();
        let Some(ToInterface::Strip(read)) = read_from_core(&mut bytes.as_slice()).unwrap() else { panic!("not a strip") };
        assert_eq!(read, sent, "navigating {navigating}");
    }
    let (mut off, mut on) = (Vec::new(), Vec::new());
    write_to_interface(&mut off, &ToInterface::Strip(strip())).unwrap();
    write_to_interface(&mut on, &ToInterface::Strip(StripState { navigating: true, ..strip() })).unwrap();
    let differ: Vec<usize> = (0..off.len()).filter(|&at| off[at] != on[at]).collect();
    assert_eq!(differ.len(), 1, "one byte says it: {differ:?}");
    let at = differ[0];
    assert_eq!((off[at], on[at]), (0, 1));
    for bad in [2, 0x80, 0xFF] {
        off[at] = bad;
        assert!(matches!(read_from_core(&mut off.as_slice()), Err(ProtocolError::BadValue("strip navigating"))), "{bad:#x}");
    }
}
