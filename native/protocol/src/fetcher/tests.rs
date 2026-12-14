//! The fetcher pipe's tests: every kind round trips, state messages keep
//! their lengths and values, and malformed contents and exchanges are
//! refused.

use super::*;
use crate::ProtocolError;

#[test]
fn every_kind_round_trips() {
    for message in [
        FromFetcher::Contents(vec![Entry::Section("News".into()), Entry::Page { page: 0x101, title: "Headlines".into(), subpages: 12 }]),
        FromFetcher::Page { origin: Origin::PushedPackets, bytes: vec![0; 42] },
        FromFetcher::Page { origin: Origin::Fetched, bytes: vec![1, 2, 3] },
        FromFetcher::Page { origin: Origin::FetchedPage, bytes: b"PN,10000\\n".to_vec() },
        FromFetcher::Page { origin: Origin::FetchedPackets, bytes: vec![0; 84] },
        FromFetcher::Page { origin: Origin::FetchedPacketsPiece, bytes: vec![0; 84] },
        FromFetcher::Notice("Opened".into()),
        FromFetcher::ChannelName("NeoTeletext demo site".into()),
        FromFetcher::ChannelName(String::new()),
        FromFetcher::ChannelFile(vec!["name: NeoTeletext demo site".into(), "alias: weather -> 400".into()]),
        FromFetcher::ChannelFile(Vec::new()),
        FromFetcher::Denied { status: 404, place: "302/0002".into() },
        FromFetcher::Denied { status: 503, place: String::new() },
        FromFetcher::Redirected("https://b.example/teletext/".into()),
        FromFetcher::PageRedirect { page: 0x302, sub: 2, query: None },
        FromFetcher::PageRedirect { page: 0x302, sub: 2, query: Some("a=1".into()) },
        FromFetcher::PageRedirect { page: 0x302, sub: neoteletext_core::limits::SUBCODE_ANY, query: None },
        FromFetcher::ProgramRedirect("https://b.example/teletext/302".into()),
        FromFetcher::PushVersion(neoteletext_input::OLDEST_VERSION),
        FromFetcher::PushVersion(neoteletext_input::VERSION),
        FromFetcher::Pushing(true),
        FromFetcher::Exchange { method: "GET".into(), url: "https://a.example/100.tti".into(), status: 200, bytes: 512, elapsed_us: 1_234 },
        FromFetcher::Confined,
        FromFetcher::ProxyFailed,
        FromFetcher::TimedOut,
        FromFetcher::CertificateRefused(CertificateProblem::Expired),
        FromFetcher::CertificateRefused(CertificateProblem::Handshake),
        FromFetcher::StateChallenged { request: 7, challenge: [0xA5; CHALLENGE_BYTES], create: true },
        FromFetcher::StateChallenged { request: u32::MAX, challenge: [0; CHALLENGE_BYTES], create: false },
        FromFetcher::StateEndReceived { key_id: [3; KEY_ID_BYTES] },
        FromFetcher::StateKeepOffered,
        FromFetcher::SubPages {
            page: 0x210,
            version: "4be81f7a09c2d635".into(),
            part: SubPageRows { count: 8_190, first: 8_128, rows: vec![(0x0001, String::new()), (0x3F7E, "The last".into())] },
        },
        FromFetcher::SubPagesMissing { page: 0x210, part: 0 },
        FromFetcher::SubPagesMissing { page: 0x210, part: 127 },
        FromFetcher::SubPagesFailed { page: 0x210, part: 3 },
        FromFetcher::NoContents,
        FromFetcher::BundleSettled,
        FromFetcher::Refresh(5),
        FromFetcher::Refresh(86_400),
        FromFetcher::Refused { file: RefusedFile::Channel, status: Some(500) },
        FromFetcher::Refused { file: RefusedFile::Bundle, status: None },
        FromFetcher::Refused { file: RefusedFile::Contents, status: Some(403) },
        FromFetcher::Refused { file: RefusedFile::Page(0x210), status: Some(200) },
        // TODO-1531 item 3, DOC-1956: a channel's LOG record, with a page and
        // without, at the bound of its text.
        FromFetcher::ChannelLog { level: interface_core::console::Level::Warning, page: Some(0x899), text: "Weather feed late".into() },
        FromFetcher::ChannelLog { level: interface_core::console::Level::Info, page: None, text: "x".repeat(crate::decoder::MAX_CHANNEL_LOG) },
        // TODO-1531 item 4: REQ-1462's count of invalid packets, and DEC-1467's
        // connecting and live.
        FromFetcher::InvalidPackets { total: 0 },
        FromFetcher::InvalidPackets { total: u64::MAX },
        FromFetcher::Connecting(true),
        FromFetcher::Connecting(false),
        #[cfg(feature = "interaction")]
        FromFetcher::RoundTrip { microseconds: 190 },
    ] {
        let mut bytes = Vec::new();
        write_to_core(&mut bytes, &message).unwrap();
        assert_eq!(read_from_fetcher(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
    for message in [
        ToFetcher::StateAnswer {
            request: 7,
            reply: StateReply::Proof {
                algorithm: Algorithm::Ed25519,
                lifetime: Lifetime::Remembered,
                public_key: [1; PUBLIC_KEY_BYTES],
                signature: [2; SIGNATURE_BYTES],
            },
        },
        ToFetcher::StateAnswer { request: 8, reply: StateReply::None(NoneReason::NoGesture) },
        ToFetcher::StateSendOffer,
        ToFetcher::StateSendNone(NoneReason::Forgotten),
        ToFetcher::FetchContents,
        ToFetcher::TabOpens,
        ToFetcher::TabLeaves,
        ToFetcher::FetchPage { page: 0x210 },
        ToFetcher::FetchSubPages { page: 0x210, part: 0 },
        ToFetcher::FetchSubPages { page: 0x210, part: 127 },
        ToFetcher::FetchSubPage { page: 0x210, subcode: 0x3F7E },
        // Push protocol 9 (page-rules.md RULE-46): a viewer's input goes
        // only inside a RULE_EVENT, which is never a contact's move alone.
        #[cfg(feature = "interaction")]
        ToFetcher::Send { bytes: crate::interaction::tests::rule_event(), move_of: None, more: true },
        #[cfg(feature = "interaction")]
        ToFetcher::Send { bytes: crate::interaction::tests::rule_event(), move_of: None, more: false },
        #[cfg(feature = "interaction")]
        ToFetcher::MeasureRoundTrip(true),
        #[cfg(feature = "interaction")]
        ToFetcher::MeasureRoundTrip(false),
    ] {
        let mut bytes = Vec::new();
        write_to_fetcher(&mut bytes, &message).unwrap();
        assert_eq!(read_to_fetcher(&mut bytes.as_slice()).unwrap().unwrap(), message);
    }
}

// REQ-INT-140: a page the descriptor opens at is a page, like any other
// number a fetcher sends.
#[test]
fn an_initial_page_is_a_page() {
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &FromFetcher::InitialPage(0x302)).unwrap();
    assert_eq!(read_from_fetcher(&mut bytes.as_slice()).unwrap().unwrap(), FromFetcher::InitialPage(0x302));
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &FromFetcher::InitialPage(0x0FF)).unwrap();
    assert!(read_from_fetcher(&mut bytes.as_slice()).is_err());
}

/// A hostile fetcher may write any byte: a region is four bits, and one.
#[test]
fn a_region_is_four_bits() {
    let read = |payload: &[u8]| {
        let mut bytes = Vec::new();
        write_to_core(&mut bytes, &FromFetcher::Region(None)).unwrap();
        let kind_and_length = bytes.len();
        bytes[kind_and_length - 4..].copy_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
        bytes.extend_from_slice(payload);
        read_from_fetcher(&mut bytes.as_slice())
    };
    assert_eq!(read(&[]).unwrap().unwrap(), FromFetcher::Region(None));
    assert_eq!(read(&[6]).unwrap().unwrap(), FromFetcher::Region(Some(6)));
    assert!(read(&[16]).is_err());
    assert!(read(&[6, 6]).is_err());
}

/// VS-119: a state message is of its exact length, and every value one the
/// protocol names; a fetcher may not send the trusted core's answers.
#[test]
fn state_messages_are_exact() {
    let framed = |kind: u8, payload: &[u8]| {
        let mut bytes = vec![kind];
        bytes.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
        bytes.extend_from_slice(payload);
        bytes
    };
    let mut challenge = vec![0, 0, 0, 1];
    challenge.extend_from_slice(&[9; CHALLENGE_BYTES]);
    let mut wrong_flag = challenge.clone();
    wrong_flag.push(2);
    assert!(read_from_fetcher(&mut framed(KIND_STATE_CHALLENGED, &wrong_flag).as_slice()).is_err(), "create is 0 or 1");
    assert!(read_from_fetcher(&mut framed(KIND_STATE_CHALLENGED, &challenge).as_slice()).is_err(), "too short");
    challenge.extend_from_slice(&[1, 0]);
    assert!(read_from_fetcher(&mut framed(KIND_STATE_CHALLENGED, &challenge).as_slice()).is_err(), "too long");
    assert!(read_from_fetcher(&mut framed(KIND_STATE_END_RECEIVED, &[0; KEY_ID_BYTES - 1]).as_slice()).is_err());
    assert!(read_from_fetcher(&mut framed(KIND_STATE_KEEP_OFFERED, &[0]).as_slice()).is_err());
    let mut proof = vec![0, 0, 0, 1, 1, 9, 0];
    proof.extend_from_slice(&[0; PUBLIC_KEY_BYTES + SIGNATURE_BYTES]);
    assert!(read_to_fetcher(&mut framed(KIND_STATE_ANSWER, &proof).as_slice()).is_err(), "no algorithm 9");
    assert!(read_to_fetcher(&mut framed(KIND_STATE_ANSWER, &[0, 0, 0, 1, 0, 5]).as_slice()).is_err(), "no reason 5");
    assert!(read_to_fetcher(&mut framed(KIND_STATE_ANSWER, &[0, 0, 0, 1, 2, 0]).as_slice()).is_err(), "no reply 2");
    assert!(read_to_fetcher(&mut framed(KIND_STATE_SEND_NONE, &[7]).as_slice()).is_err());
    let mut bytes = Vec::new();
    write_to_fetcher(&mut bytes, &ToFetcher::StateSendOffer).unwrap();
    assert!(matches!(read_from_fetcher(&mut bytes.as_slice()), Err(ProtocolError::UnknownKind(KIND_STATE_SEND_OFFER))));
}

#[test]
fn malformed_contents_are_refused() {
    // A hexadecimal page number.
    let bytes = [KIND_CONTENTS, 0, 0, 0, 7, 0, 1, ENTRY_PAGE, 0x1A, 0x00, 0, 0];
    assert!(matches!(read_from_fetcher(&mut bytes.as_slice()), Err(ProtocolError::BadValue("page number"))));
    // An unknown entry kind.
    let bytes = [KIND_CONTENTS, 0, 0, 0, 3, 0, 1, 9];
    assert!(matches!(read_from_fetcher(&mut bytes.as_slice()), Err(ProtocolError::BadValue("contents entry"))));
    // An exchange's status out of range, and a method that is not one.
    let exchange = |method: &[u8], status: u16| {
        let mut payload = vec![0, u8::try_from(method.len()).unwrap()];
        payload.extend_from_slice(method);
        payload.extend_from_slice(&[0, 1, b'/']);
        payload.extend_from_slice(&status.to_be_bytes());
        payload.extend_from_slice(&[0; 16]);
        let mut bytes = vec![KIND_EXCHANGE, 0, 0, 0, u8::try_from(payload.len()).unwrap()];
        bytes.extend(payload);
        read_from_fetcher(&mut bytes.as_slice())
    };
    assert!(exchange(b"GET", 200).is_ok());
    assert!(matches!(exchange(b"GET", 99), Err(ProtocolError::BadValue("status"))));
    assert!(matches!(exchange(b"GET", 600), Err(ProtocolError::BadValue("status"))));
    assert!(matches!(exchange(b"get\n", 200), Err(ProtocolError::BadValue("method"))));
    assert!(matches!(exchange(b"", 200), Err(ProtocolError::BadValue("method"))));
    assert!(matches!(exchange(b"VERYLONGMETHOD", 200), Err(ProtocolError::BadValue("text too long"))));
    let bytes = [KIND_PROXY_FAILED, 0, 0, 0, 1, 0];
    assert!(read_from_fetcher(&mut bytes.as_slice()).is_err(), "nothing after it");
    // A fetcher sending a decoder's kind.
    let bytes = [65, 0, 0, 0, 0];
    assert!(matches!(read_from_fetcher(&mut bytes.as_slice()), Err(ProtocolError::UnknownKind(65))));
}

/// REQ-1888, DOC-1869: a part of a list is at most [`ROWS_PER_PART`] rows
/// from a part's first place, of a version of at most 16 characters, a
/// part's number below [`MAX_LIST_PARTS`], within the standard's 8,190
/// sub-pages a page; a sub-page fetched is one sub-page, never 3F7F, "any".
#[test]
fn lists_and_sub_pages_keep_their_bounds() {
    let title = "T".repeat(40);
    let version = "v".repeat(MAX_LIST_VERSION);
    let full = SubPageRows { count: 8_190, first: 0, rows: vec![(0x0101, title); ROWS_PER_PART] };
    let part = |part: SubPageRows| FromFetcher::SubPages { page: 0x210, version: version.clone(), part };
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &part(full.clone())).unwrap();
    assert!(bytes.len() <= MAX_PAYLOAD, "a whole part with every title at its longest is one message");
    let over = SubPageRows { rows: vec![(0x0101, String::new()); ROWS_PER_PART + 1], ..full.clone() };
    assert!(write_to_core(&mut Vec::new(), &part(over)).is_err(), "a 65th row");
    let beyond = SubPageRows { count: 8_191, ..full.clone() };
    assert!(write_to_core(&mut Vec::new(), &part(beyond)).is_err());
    let misplaced = SubPageRows { first: 1, rows: vec![(0x0101, String::new())], ..full.clone() };
    assert!(write_to_core(&mut Vec::new(), &part(misplaced)).is_err(), "not a part's first place");
    let long = FromFetcher::SubPages { page: 0x210, version: "v".repeat(MAX_LIST_VERSION + 1), part: full };
    assert!(write_to_core(&mut Vec::new(), &long).is_err(), "a version of 17 characters");
    // Page 210, version "v", 8,190 sub-pages, the first row at `place`, one
    // row: sub-code 0101 with no title.
    let forged = |place: u8| [KIND_SUBPAGES, 0, 0, 0, 15, 0x02, 0x10, 0, 1, b'v', 0x1F, 0xFE, 0, place, 0, 1, 0x01, 0x01, 0, 0];
    assert!(read_from_fetcher(&mut forged(64).as_slice()).is_ok(), "a part at place 64");
    assert!(read_from_fetcher(&mut forged(1).as_slice()).is_err(), "a forged part at place 1");
    assert!(write_to_fetcher(&mut Vec::new(), &ToFetcher::FetchSubPages { page: 0x210, part: 128 }).is_err(), "past the last part");
    assert!(write_to_core(&mut Vec::new(), &FromFetcher::SubPagesMissing { page: 0x210, part: 128 }).is_err());
    assert!(write_to_fetcher(&mut Vec::new(), &ToFetcher::FetchSubPage { page: 0x210, subcode: 0x3F7F }).is_err(), "3F7F names no sub-page");
    assert!(write_to_fetcher(&mut Vec::new(), &ToFetcher::FetchSubPage { page: 0x210, subcode: 0x0080 }).is_err(), "not a sub-code");
    let forged = [KIND_FETCH_SUBPAGE, 0, 0, 0, 4, 0x02, 0x10, 0x3F, 0x7F];
    assert!(read_to_fetcher(&mut forged.as_slice()).is_err());
    // Neither side takes the other's.
    let mut bytes = Vec::new();
    write_to_fetcher(&mut bytes, &ToFetcher::FetchSubPages { page: 0x210, part: 0 }).unwrap();
    assert!(read_from_fetcher(&mut bytes.as_slice()).is_err());
}

/// REQ-RCH-035: a message the trusted core marks as a contact's move is
/// that contact's move alone, on both sides of the pipe, so a fetcher
/// holds nothing else in a contact's slot; `more` is a flag.
#[cfg(feature = "interaction")]
#[test]
fn a_move_is_marked_only_as_its_own_contacts() {
    // DOC-1963: a move to the dot (121, 100); a key.
    let mouse_move = vec![0xFF, 0x02, 0x80, 0x04, 0x00, 0x06, 0x00, 0x0A, 0x05, 0x79, 0x64];
    let second_finger_move = vec![0xFF, 0x44, 0x0A, 0x80, 0x04, 0x00, 0x06, 0x01, 0x0B, 0x05, 0x85, 0x01, 0x64];
    let enter = vec![0xFF, 0x01, 0x80, 0x04, 0x00, 0x04, 0x02];
    let mut two_moves = mouse_move.clone();
    two_moves.extend_from_slice(&mouse_move);
    for (bytes, move_of) in [
        (mouse_move.clone(), Some(1)),
        (second_finger_move, Some(0)),
        (enter, Some(0)),
        (two_moves, Some(0)),
        (mouse_move.clone(), Some(u8::try_from(neoteletext_input::MAX_CONTACTS).unwrap())),
    ] {
        let message = ToFetcher::Send { bytes: bytes.clone(), move_of, more: false };
        assert!(write_to_fetcher(&mut Vec::new(), &message).is_err(), "{bytes:?} as {move_of:?}");
        let mut payload = vec![move_of.unwrap(), 0];
        payload.extend_from_slice(&bytes);
        let mut framed = vec![KIND_SEND];
        framed.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
        framed.extend_from_slice(&payload);
        assert!(read_to_fetcher(&mut framed.as_slice()).is_err(), "{bytes:?} as {move_of:?}");
    }
    let mut payload = vec![0, 2];
    payload.extend_from_slice(&mouse_move);
    let mut framed = vec![KIND_SEND];
    framed.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
    framed.extend_from_slice(&payload);
    assert!(read_to_fetcher(&mut framed.as_slice()).is_err(), "more is a flag");
    let bad_measure = [KIND_MEASURE_ROUND_TRIP, 0, 0, 0, 1, 2];
    assert!(read_to_fetcher(&mut bad_measure.as_slice()).is_err(), "measure is a flag");
    // A fetcher may not send the trusted core's messages, nor the core a fetcher's.
    let mut bytes = Vec::new();
    write_to_fetcher(&mut bytes, &ToFetcher::MeasureRoundTrip(true)).unwrap();
    assert!(matches!(read_from_fetcher(&mut bytes.as_slice()), Err(ProtocolError::UnknownKind(KIND_MEASURE_ROUND_TRIP))));
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &FromFetcher::RoundTrip { microseconds: 1 }).unwrap();
    assert!(matches!(read_to_fetcher(&mut bytes.as_slice()), Err(ProtocolError::UnknownKind(KIND_ROUND_TRIP))));
}

/// REQ-708: a refusal carries a real status or none, and a file by its role.
#[test]
fn a_refusal_is_held_to_its_bounds() {
    let refused = |status| FromFetcher::Refused { file: RefusedFile::Page(0x100), status };
    assert!(write_to_core(&mut Vec::new(), &refused(Some(9_999))).is_err(), "no status has four digits");
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &refused(Some(500))).unwrap();
    // The status's high byte.
    let high = bytes.len() - 2;
    bytes[high] = 0xFF;
    assert!(read_from_fetcher(&mut bytes.as_slice()).is_err(), "a status out of bounds closes the fetcher");
    let mut page_of_the_channel = Vec::new();
    write_to_core(&mut page_of_the_channel, &FromFetcher::Refused { file: RefusedFile::Channel, status: None }).unwrap();
    let place = page_of_the_channel.len() - 3;
    page_of_the_channel[place] = 1;
    assert!(read_from_fetcher(&mut page_of_the_channel.as_slice()).is_err(), "a channel's file has no page");
}

/// REQ-704: a `refresh` outside what `channel.ttx` may declare is refused on
/// both sides, so a fetcher cannot have the core ask too often.
#[test]
fn a_refresh_is_held_to_its_bounds() {
    assert!(write_to_core(&mut Vec::new(), &FromFetcher::Refresh(MIN_REFRESH_SECONDS - 1)).is_err());
    assert!(write_to_core(&mut Vec::new(), &FromFetcher::Refresh(MAX_REFRESH_SECONDS + 1)).is_err());
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &FromFetcher::Refresh(MIN_REFRESH_SECONDS)).unwrap();
    let last = bytes.len() - 1;
    bytes[last] = 1;
    assert!(read_from_fetcher(&mut bytes.as_slice()).is_err());
}

/// A message of `kind` with `payload`, as a hostile fetcher could write it.
fn crafted(kind: u8, payload: &[u8]) -> Result<Option<FromFetcher>, ProtocolError> {
    let mut bytes = vec![kind];
    bytes.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
    bytes.extend_from_slice(payload);
    read_from_fetcher(&mut bytes.as_slice())
}

// TODO-1531 item 3, DOC-1956: a channel's log line names a page the browser
// can show or none, and holds at most MAX_CHANNEL_LOG bytes, however the
// fetcher writes it. Since TODO-2048 a page with a hexadecimal digit is one
// the browser shows (`Fields::channel_page`); a reserved number is not.
#[test]
fn a_channel_log_line_is_bounded() {
    let log = |page: u16, text: &[u8]| {
        let mut payload = vec![2];
        payload.extend_from_slice(&page.to_be_bytes());
        payload.extend_from_slice(&u16::try_from(text.len()).unwrap().to_be_bytes());
        payload.extend_from_slice(text);
        crafted(KIND_CHANNEL_LOG, &payload)
    };
    assert_eq!(
        log(0x100, b"ok").unwrap().unwrap(),
        FromFetcher::ChannelLog { level: interface_core::console::Level::Info, page: Some(0x100), text: "ok".into() }
    );
    assert!(matches!(log(0x0FF, b"ok"), Err(ProtocolError::BadValue("page number"))));
    assert!(matches!(log(0x900, b"ok"), Err(ProtocolError::BadValue("page number"))));
    assert!(log(0x1A0, b"ok").is_ok(), "a page with a hexadecimal digit");
    assert!(matches!(log(0x1FF, b"ok"), Err(ProtocolError::BadValue("page number"))), "a reserved page number");
    assert!(log(0x100, &[b'x'; crate::decoder::MAX_CHANNEL_LOG]).is_ok());
    assert!(matches!(log(0x100, &[b'x'; crate::decoder::MAX_CHANNEL_LOG + 1]), Err(ProtocolError::BadValue("log line too long"))));
    let mut level = vec![3, 0, 0, 0, 0];
    assert!(matches!(crafted(KIND_CHANNEL_LOG, &level), Err(ProtocolError::BadValue("log level"))));
    level[0] = 0;
    assert!(crafted(KIND_CHANNEL_LOG, &level).is_ok());
    // A writer cuts its text at the bound and refuses a page it cannot show.
    let over_the_bound =
        FromFetcher::ChannelLog { level: interface_core::console::Level::Error, page: None, text: "y".repeat(crate::decoder::MAX_CHANNEL_LOG + 9) };
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &over_the_bound).unwrap();
    let Some(FromFetcher::ChannelLog { text, .. }) = read_from_fetcher(&mut bytes.as_slice()).unwrap() else { panic!("a log line") };
    assert_eq!(text.len(), crate::decoder::MAX_CHANNEL_LOG);
    let outside = FromFetcher::ChannelLog { level: interface_core::console::Level::Error, page: Some(0x0A0), text: String::new() };
    assert!(write_to_core(&mut Vec::new(), &outside).is_err());
}

// TODO-1531 item 4: a flag is 0 or 1, and a count is its eight bytes exactly.
#[test]
fn connecting_and_invalid_packets_are_exact() {
    assert_eq!(crafted(KIND_CONNECTING, &[1]).unwrap().unwrap(), FromFetcher::Connecting(true));
    assert!(matches!(crafted(KIND_CONNECTING, &[2]), Err(ProtocolError::BadValue("connecting"))));
    assert!(crafted(KIND_CONNECTING, &[]).is_err());
    assert!(crafted(KIND_CONNECTING, &[0, 0]).is_err());
    assert_eq!(crafted(KIND_INVALID_PACKETS, &7_u64.to_be_bytes()).unwrap().unwrap(), FromFetcher::InvalidPackets { total: 7 });
    assert!(crafted(KIND_INVALID_PACKETS, &[0; 7]).is_err());
    assert!(crafted(KIND_INVALID_PACKETS, &[0; 9]).is_err());
}

/// RULE-46 (REQ-6534): under push protocol 9 the trusted core cannot give
/// a fetcher a viewer's input outside a `RULE_EVENT`: bare text, a bare
/// KEY and a bare MOUSE move are refused as they are written.
#[cfg(feature = "interaction")]
#[test]
fn bare_input_is_refused_for_the_fetcher() {
    let bare_key = b"a\xFF\x01\x80\x04\x00\x04\x02".to_vec();
    let bare_move = vec![0xFF, 0x02, 0x80, 0x04, 0x00, 0x06, 0x00, 0x0A, 0x05, 0x79, 0x64];
    assert!(write_to_fetcher(&mut Vec::new(), &ToFetcher::Send { bytes: bare_key, move_of: None, more: false }).is_err());
    assert!(write_to_fetcher(&mut Vec::new(), &ToFetcher::Send { bytes: bare_move.clone(), move_of: None, more: false }).is_err());
    assert!(write_to_fetcher(&mut Vec::new(), &ToFetcher::Send { bytes: bare_move, move_of: Some(0), more: false }).is_err());
}

/// REQ-6641: a channel's name is carried raw, at most `MAX_TAB_TITLE`
/// bytes; a longer one is cut on the way out and refused on the way in.
#[test]
fn a_channel_name_is_bounded() {
    let mut bytes = Vec::new();
    write_to_core(&mut bytes, &FromFetcher::ChannelName("é".repeat(MAX_TAB_TITLE))).unwrap();
    let Some(FromFetcher::ChannelName(name)) = read_from_fetcher(&mut bytes.as_slice()).unwrap() else { panic!("a name") };
    assert!(name.len() <= MAX_TAB_TITLE && name.chars().all(|character| character == 'é'), "cut on a character boundary");
    let mut payload = u16::try_from(MAX_TAB_TITLE + 1).unwrap().to_be_bytes().to_vec();
    payload.extend(core::iter::repeat_n(b'a', MAX_TAB_TITLE + 1));
    let mut hostile = Vec::new();
    write_to_core(&mut hostile, &FromFetcher::ChannelName(String::new())).unwrap();
    let header = hostile.len() - 2;
    hostile.truncate(header - 4);
    hostile.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
    hostile.extend_from_slice(&payload);
    assert!(read_from_fetcher(&mut hostile.as_slice()).is_err(), "a longer name is refused");
}

/// REQ-6980: every message between the trusted core and a fetcher process
/// names its tab, 32 bits big-endian before the message, both ways.
#[test]
fn a_message_names_its_tab_both_ways() {
    let mut to_fetcher = Vec::new();
    write_to_fetcher_for(&mut to_fetcher, 7, &ToFetcher::TabOpens).unwrap();
    write_to_fetcher_for(&mut to_fetcher, u32::MAX, &ToFetcher::FetchPage { page: 0x210 }).unwrap();
    write_to_fetcher_for(&mut to_fetcher, 7, &ToFetcher::TabLeaves).unwrap();
    assert_eq!(to_fetcher[..4], [0, 0, 0, 7], "the tab's number comes first, big-endian");
    let mut input = to_fetcher.as_slice();
    assert_eq!(read_to_fetcher_for(&mut input).unwrap(), Some((7, ToFetcher::TabOpens)));
    assert_eq!(read_to_fetcher_for(&mut input).unwrap(), Some((u32::MAX, ToFetcher::FetchPage { page: 0x210 })));
    assert_eq!(read_to_fetcher_for(&mut input).unwrap(), Some((7, ToFetcher::TabLeaves)));
    assert_eq!(read_to_fetcher_for(&mut input).unwrap(), None, "a clean end");

    let mut to_core = Vec::new();
    write_to_core_for(&mut to_core, PROCESS_TAB, &FromFetcher::Confined).unwrap();
    write_to_core_for(&mut to_core, 9, &FromFetcher::Pushing(true)).unwrap();
    let mut input = to_core.as_slice();
    assert_eq!(read_from_fetcher_for(&mut input).unwrap(), Some((PROCESS_TAB, FromFetcher::Confined)));
    assert_eq!(read_from_fetcher_for(&mut input).unwrap(), Some((9, FromFetcher::Pushing(true))));
    assert_eq!(read_from_fetcher_for(&mut input).unwrap(), None);
}

/// REQ-6980: a message without its tab number is refused. Written as
/// before the requirement, its first bytes are read as a tab number and
/// what follows is no message: the pipe's end, or a kind no side accepts.
#[test]
fn a_message_without_its_tab_is_refused() {
    let mut untagged = Vec::new();
    write_to_core(&mut untagged, &FromFetcher::Confined).unwrap();
    assert!(read_from_fetcher_for(&mut untagged.as_slice()).is_err(), "the pipe ends where the message must be");
    let mut untagged = Vec::new();
    write_to_fetcher(&mut untagged, &ToFetcher::FetchPage { page: 0x210 }).unwrap();
    write_to_fetcher(&mut untagged, &ToFetcher::FetchPage { page: 0x210 }).unwrap();
    assert!(read_to_fetcher_for(&mut untagged.as_slice()).is_err());
    // A tab number alone, with the pipe ended after it.
    assert!(read_to_fetcher_for(&mut [0_u8, 0, 0, 7].as_slice()).is_err());
    assert!(read_from_fetcher_for(&mut [0_u8, 0, 0, 7].as_slice()).is_err());
}

/// REQ-6980: a tab's writer writes messages without their tab, and
/// `name_tab` puts the tab before each whole one, leaving a message cut
/// short for the bytes that complete it.
#[test]
fn whole_messages_are_named_and_a_cut_one_waits() {
    let mut written = Vec::new();
    write_to_core(&mut written, &FromFetcher::Pushing(true)).unwrap();
    write_to_core(&mut written, &FromFetcher::Notice("Opened".into())).unwrap();
    let whole = written.clone();
    let cut = written.split_off(whole.len() - 3);
    let mut named = Vec::new();
    name_tab(5, &mut written, &mut named);
    let mut input = named.as_slice();
    assert_eq!(read_from_fetcher_for(&mut input).unwrap(), Some((5, FromFetcher::Pushing(true))));
    assert_eq!(read_from_fetcher_for(&mut input).unwrap(), None, "the cut message is not passed on");
    assert!(!written.is_empty(), "and is kept");
    written.extend_from_slice(&cut);
    let mut named = Vec::new();
    name_tab(5, &mut written, &mut named);
    assert_eq!(read_from_fetcher_for(&mut named.as_slice()).unwrap(), Some((5, FromFetcher::Notice("Opened".into()))));
    assert_eq!(written, [] as [u8; 0]);
}
