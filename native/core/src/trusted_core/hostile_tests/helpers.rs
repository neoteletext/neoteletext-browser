//! The trusted core against hostile helpers (finding P13-2 of the security
//! review of 3 December 2026, TODO-7603 section 2; REQ-4276): a channel's
//! decoder, a fetcher, the sound helper and the phone keyboard, each
//! compromised, send the core every kind of message their readers let
//! through, as fast as the core takes them. Each message is made at the
//! byte level, as a compromised helper writes it, and read by that
//! helper's own reader, as the core reads its pipe; what the reader
//! passes is handed to the core's event handling (`run::handle`), then
//! its timed work and flush, exactly as its event loop does.
//!
//! What is checked: no helper's message ends the core (an error from
//! `handle`, its timed work or its flush would end the event loop, and the
//! browser with it, which is beyond what a helper may reach: its own pipe);
//! nothing panics; no helper's message hands a page to the web browser or
//! starts a helper outside the browser's roles; and everything the core
//! wrote to the interface, and to its decoders and fetchers, is accepted by
//! that process's own reader. A pick record naming more drawings than
//! `MAX_PICK_ORIGINS` (finding P13-1) made the core write what the
//! interface's writer refuses, and so ended the browser: these rounds find
//! it on the code before its fix.

#![allow(clippy::arithmetic_side_effects, reason = "a test's counts and sizes")]

use std::io::Write as _;
use std::sync::mpsc;

use interface_core::canvas::PageKey;
use neoteletext::bookmarks::Bookmarks;
use neoteletext::outbox::Outbox;
use neoteletext::settings::Settings;
use protocol::decoder::{FromDecoder, read_from_decoder};
use protocol::fetcher::{FromFetcher, read_from_fetcher};
use protocol::regis::{MAX_PICK_ORIGINS, MAX_PICK_RUNS, PickOrigin, PictureLanguage, REGIS_COLOURS, RegisArea, RegisPick, RegisPicture};
use protocol::sound::{FromSound, read_from_sound};
use protocol::{ToCore, ToInterface};

use super::super::run::handle;
use super::super::{Core, Event};
use super::watch::{Watch, check_helpers};
use super::{MAX_MADE, Random, Sink, TRIES, framed, payload};
use crate::session::Session;

/// Messages made in a run, of all four helpers: enough to reach every kind
/// each reader takes many times, quick enough for the commit gate.
const HELPER_ROUNDS: usize = 4_000;
/// One decoder message in this many is a ReGIS or NAPLPS picture with a
/// pick record, the message of finding P13-1; each is a whole picture, so
/// they are kept fewer than the small messages.
const PICTURE_EVERY: usize = 6;
/// The bytes of a frame's header on every pipe: its kind and its payload's
/// length, 32 bits big-endian (`protocol`'s framing, the engine's).
const HEADER_BYTES: usize = 1 + 4;
/// The bytes one pick run is sent in: its drawing and its length, 16 bits
/// each; the runs are a picture message's last bytes.
const RUN_BYTES: usize = 2 + 2;
/// The rounds between two readings of what the core sent the interface,
/// so that the pictures written are not all held at once.
const READ_INTERFACE_EVERY: usize = 64;
/// The page every made message names: one the tabs show.
const PAGE: u16 = 0x100;

/// The colours of the frames the decoder's samples send.
const FRAME_PALETTE: [[u8; 3]; 2] = [[0, 0, 0], [255, 255, 255]];

/// The rectangle of the decoder's sample of a changed rectangle: small, so
/// that a byte changed in it often falls in its area's fields.
const FRAME_AREAS: [protocol::frame::PageArea; 2] =
    [protocol::frame::PageArea { x: 36, y: 40, width: 4, height: 3 }, protocol::frame::PageArea { x: 400, y: 460, width: 8, height: 20 }];
/// The web channels whose tabs the rounds' helpers serve.
const CHANNELS: [&str; 3] = ["https://news.invalid/teletext/", "https://sport.invalid/teletext/", "https://weather.invalid/teletext/"];

/// The helper a round's message comes from.
#[derive(Clone, Copy, Debug)]
enum Helper {
    Decoder,
    Fetcher,
    Sound,
    #[cfg(feature = "phone-keyboard")]
    Phone,
}

impl Helper {
    /// Every helper, in the order of their shapes.
    const ALL: &'static [Self] = &[
        Self::Decoder,
        Self::Fetcher,
        Self::Sound,
        #[cfg(feature = "phone-keyboard")]
        Self::Phone,
    ];

    /// Whether this helper's own reader, as the core reads its pipe, takes
    /// `bytes` as one message.
    fn accepts(self, bytes: &[u8]) -> bool {
        let mut input = bytes;
        match self {
            Self::Decoder => matches!(read_from_decoder(&mut input), Ok(Some(_))),
            Self::Fetcher => matches!(read_from_fetcher(&mut input), Ok(Some(_))),
            Self::Sound => matches!(read_from_sound(&mut input), Ok(Some(_))),
            #[cfg(feature = "phone-keyboard")]
            Self::Phone => matches!(protocol::keyboard::read_from_keyboard(&mut input), Ok(Some(_))),
        }
    }

    /// The event the core's reader thread of this helper makes of `bytes`,
    /// for a helper the core holds now; none when the reader refuses them,
    /// as it closes that helper's pipe, or when no such helper runs.
    fn event(self, core: &Core, bytes: &[u8], random: &mut Random) -> Option<Event> {
        let mut input = bytes;
        match self {
            Self::Decoder => {
                let message = read_from_decoder(&mut input).ok()??;
                let live: Vec<(u32, u64)> = core.decoders.iter().map(|(channel, decoder)| (*channel, decoder.generation())).collect();
                let (channel, generation) = *live.get(random.below(live.len()))?;
                Some(Event::Decoded(channel, generation, message))
            }
            Self::Fetcher => {
                let message = read_from_fetcher(&mut input).ok()??;
                let live: Vec<(u32, u64)> = core.fetchers.iter().map(|(channel, fetcher)| (*channel, fetcher.generation())).collect();
                let (channel, generation) = *live.get(random.below(live.len()))?;
                Some(Event::Fetched(channel, generation, message))
            }
            Self::Sound => read_from_sound(&mut input).ok()?.map(Event::Sound),
            #[cfg(feature = "phone-keyboard")]
            Self::Phone => protocol::keyboard::read_from_keyboard(&mut input).ok()?.map(|message| Event::Phone(core.phone_generation, message)),
        }
    }
}

/// The kinds and lengths `helper`'s reader accepts, found by trying each,
/// as the interface's rounds learn theirs: from the reader itself, never
/// from a copy of the protocol that could drift.
fn shapes_of(random: &mut Random, helper: Helper) -> Vec<(u8, usize)> {
    let mut found = Vec::new();
    for kind in 0..=u8::MAX {
        for length in 0..MAX_MADE {
            if (0..TRIES).any(|_| helper.accepts(&framed(kind, length, &payload(random, length)))) {
                found.push((kind, length));
            }
        }
    }
    found
}

/// A message as its helper's pipe carries it.
fn encoded(write: impl FnOnce(&mut Vec<u8>) -> Result<(), protocol::ProtocolError>) -> Vec<u8> {
    let mut bytes = Vec::new();
    write(&mut bytes).unwrap();
    bytes
}

/// Real messages of `helper`, encoded by its own writer, about the tab of
/// `channel`, to be sent as they are or with a byte changed.
fn samples(helper: Helper, channel: u32) -> Vec<Vec<u8>> {
    match helper {
        Helper::Decoder => [
            FromDecoder::Confined,
            FromDecoder::Arrived { page: PAGE, title: "Hostile".into() },
            FromDecoder::PictureTitle { page: PAGE, title: "Hostile picture".into() },
            FromDecoder::Updated { page: PAGE },
            FromDecoder::StoreFull,
            // A whole frame and two rectangles of it changed, in two bands
            // (TODO-6563 item 3, DEC-8358): sent as they are, they are laid
            // over the frame; with a byte changed, their count, areas or
            // dots may be anything.
            FromDecoder::Frame { page: PAGE, palette: FRAME_PALETTE.to_vec(), screen: 0, indices: vec![0; protocol::frame::PAGE_DOTS] },
            FromDecoder::FrameAreas {
                page: PAGE,
                palette: FRAME_PALETTE.to_vec(),
                screen: 0,
                areas: FRAME_AREAS.to_vec(),
                indices: vec![1; FRAME_AREAS[0].dots() + FRAME_AREAS[1].dots()],
            },
        ]
        .iter()
        .map(|message| encoded(|bytes| protocol::decoder::write_to_core(bytes, message)))
        .collect(),
        Helper::Fetcher => {
            [FromFetcher::Confined, FromFetcher::Notice("unreachable".into()), FromFetcher::NoContents, FromFetcher::BundleSettled, FromFetcher::Pushing(true)]
                .iter()
                .map(|message| encoded(|bytes| protocol::fetcher::write_to_core(bytes, message)))
                .collect()
        }
        Helper::Sound => [
            FromSound::Sounding(vec![channel]),
            FromSound::Metered { channel, values: vec![0, 1] },
            FromSound::LocalOverrun { channel, count: 3 },
            FromSound::Spent { channel, microseconds: 500 },
            FromSound::RenderShare { channel, share: protocol::sound::RenderShare { used_percent: 40, fair_percent: 35 } },
            FromSound::OutputThread { thread: 2 },
            FromSound::Unlinked { link: 1 },
        ]
        .iter()
        .map(|message| encoded(|bytes| protocol::sound::write_from_sound(bytes, message)))
        .collect(),
        #[cfg(feature = "phone-keyboard")]
        Helper::Phone => {
            use protocol::keyboard::{FromKeyboard, PhoneState, write_to_core};
            [FromKeyboard::State(PhoneState::Connected), FromKeyboard::Key { down: true, name: "Enter".into() }, FromKeyboard::Text("123".into())]
                .iter()
                .map(|message| encoded(|bytes| write_to_core(bytes, message)))
                .collect()
        }
    }
}

/// A whole ReGIS or NAPLPS picture with a pick record, as a decoder writes
/// it: within every bound its reader holds (origins, runs, the picture
/// covered exactly). Half the time its runs are then rewritten in place to
/// name drawings at random, as a compromised decoder can write them
/// without its writer's check: the record of finding P13-1, which the
/// reader must refuse or the core must stand.
fn picture(random: &mut Random) -> Vec<u8> {
    let language = if random.below(4) == 0 { PictureLanguage::Naplps } else { PictureLanguage::Regis };
    let area = RegisArea::first_band(language);
    let packed = vec![random.byte(); area.pixels() / 2];
    let picture = RegisPicture { commits: 1, work: 0, language, palette: [[0; 3]; REGIS_COLOURS], number: 1, base: 0, area, packed };
    let drawing = |random: &mut Random| u16::try_from(random.below(usize::from(u16::MAX))).unwrap_or(0).saturating_add(1);
    let origins: Vec<PickOrigin> = (0..=random.below(MAX_PICK_ORIGINS))
        .map(|_| PickOrigin { drawing: drawing(random), x: i32::from(random.byte()), y: i32::from(random.byte()) })
        .collect();
    // Runs of nearly equal lengths that cover the picture exactly, each no
    // longer than a run's 16 bits can say.
    let pixels = language.pixels();
    let fewest = pixels.div_ceil(usize::from(u16::MAX)).saturating_add(1);
    let count = fewest + random.below(MAX_PICK_RUNS - fewest + 1);
    let runs: Vec<(u16, u16)> = (0..count)
        .map(|run| {
            let length = pixels / count + usize::from(run < pixels % count);
            let named = if random.below(4) == 0 { 0 } else { origins[random.below(origins.len())].drawing };
            (named, u16::try_from(length).unwrap())
        })
        .collect();
    let message = FromDecoder::Regis { page: PAGE, sub: 0, picture, pick: Some(RegisPick { origins, runs }) };
    let mut bytes = encoded(|bytes| protocol::decoder::write_to_core(bytes, &message));
    if random.below(2) == 0 {
        let runs_at = bytes.len() - count * RUN_BYTES;
        for run in bytes[runs_at..].as_chunks_mut::<RUN_BYTES>().0 {
            run[..2].copy_from_slice(&random.next().to_be_bytes()[..2]);
        }
    }
    bytes
}

/// One message of `helper` as its pipe carries it: a learnt shape with new
/// contents, a real message as it is or with a byte changed, or, from a
/// decoder, a picture with a pick record.
fn made(random: &mut Random, helper: Helper, shapes: &[(u8, usize)], samples: &[Vec<u8>]) -> Vec<u8> {
    if matches!(helper, Helper::Decoder) && random.below(PICTURE_EVERY) == 0 {
        return picture(random);
    }
    match random.below(3) {
        0 => {
            let (kind, length) = shapes[random.below(shapes.len())];
            framed(kind, length, &payload(random, length))
        }
        1 => samples[random.below(samples.len())].clone(),
        _ => {
            let mut bytes = samples[random.below(samples.len())].clone();
            let at = random.below(bytes.len());
            bytes[at] ^= 1 << random.below(8);
            bytes
        }
    }
}

/// What the core sent the interface, read as it arrives: every whole
/// frame must be one the interface's own reader takes.
#[derive(Default)]
struct ToTheInterface {
    /// Bytes of a frame not yet whole.
    pending: Vec<u8>,
    /// Messages read.
    messages: usize,
    /// Picture target lists read, and the most targets in one.
    target_lists: usize,
    most_targets: usize,
}

impl ToTheInterface {
    /// Takes in `chunk` and reads every frame it completes.
    fn take(&mut self, chunk: &[u8]) {
        self.pending.extend_from_slice(chunk);
        let mut at = 0;
        while let Some(header) = self.pending.get(at..at + HEADER_BYTES) {
            let length = usize::try_from(u32::from_be_bytes([header[1], header[2], header[3], header[4]])).unwrap();
            let Some(frame) = self.pending.get(at..at + HEADER_BYTES + length) else { break };
            let mut input = frame;
            match protocol::read_from_core(&mut input) {
                Ok(Some(message)) => {
                    self.messages += 1;
                    if let ToInterface::PictureTargets { targets, .. } = message {
                        self.target_lists += 1;
                        self.most_targets = self.most_targets.max(targets.len());
                    }
                }
                other => panic!("the core sent the interface what its reader refuses: {other:?}"),
            }
            at += HEADER_BYTES + length;
        }
        self.pending.drain(..at);
    }
}

/// How many events of each helper reached the core, a helper of that kind
/// running for a decoder's or a fetcher's; how many of the decoders' were
/// pictures with a pick record; how many messages their readers refused;
/// and how many were read when no helper of the kind ran.
#[derive(Default)]
struct Reached {
    decoder: usize,
    fetcher: usize,
    sound: usize,
    #[cfg(feature = "phone-keyboard")]
    phone: usize,
    pictures: usize,
    /// Rounds after which a frame the core holds had a rectangle laid over it.
    areas: usize,
    refused: usize,
    no_helper: usize,
}

#[test]
fn the_core_stands_against_hostile_helpers() {
    confine::raise_descriptor_limit().unwrap();
    let folder = std::env::temp_dir().join(format!("neoteletext-hostile-helpers-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let (sender, written) = mpsc::channel();
    let (events, _incoming) = mpsc::channel();
    let (broker, mut watch) = Watch::start();
    let reader = std::sync::Arc::clone(broker.as_ref().unwrap());
    let session =
        Session::with_reader(Bookmarks::default(), Box::new(move |path: &std::path::Path| reader.read_source(path).map(crate::source::Source::from_bytes)));
    let mut core = Core::new(session, None, (Settings::default(), Some(folder.clone())), events, Outbox::new(Sink(sender)), broker);
    for channel in CHANNELS {
        core.session.open(channel).unwrap();
    }
    let channel = core.session.tabs[0].channel.id;
    // Each tab chosen in turn, as the user would, so that every channel's
    // decoder and fetcher runs; its page on screen.
    core.send_window_whole().unwrap();
    for tab in 0..CHANNELS.len() {
        core.intent(ToCore::SelectTab(u8::try_from(tab).unwrap())).unwrap();
        core.tick().and_then(|()| core.flush()).unwrap();
    }
    core.intent(ToCore::Visible(vec![PageKey { channel, page: PAGE }])).unwrap();
    watch.check_timed(&core, "the tabs' start");
    assert!(!core.decoders.is_empty() && !core.fetchers.is_empty(), "the tabs' helpers were started");

    let mut random = Random(0x5EED_1303_2026);
    let shapes: Vec<Vec<(u8, usize)>> = Helper::ALL.iter().map(|helper| shapes_of(&mut random, *helper)).collect();
    let samples: Vec<Vec<Vec<u8>>> = Helper::ALL.iter().map(|helper| samples(*helper, channel)).collect();
    for (helper, found) in Helper::ALL.iter().zip(&shapes) {
        assert!(!found.is_empty(), "the {helper:?}'s reader accepted no shape");
    }
    let mut to_interface = ToTheInterface::default();
    let mut reached = Reached::default();
    for round in 0..HELPER_ROUNDS {
        let which = random.below(Helper::ALL.len());
        let helper = Helper::ALL[which];
        let bytes = made(&mut random, helper, &shapes[which], &samples[which]);
        let picture = matches!(helper, Helper::Decoder) && is_picture(&bytes);
        let Some(event) = helper.event(&core, &bytes, &mut random) else {
            if helper.accepts(&bytes) {
                reached.no_helper += 1;
            } else {
                reached.refused += 1;
            }
            continue;
        };
        match helper {
            Helper::Decoder => reached.decoder += 1,
            Helper::Fetcher => reached.fetcher += 1,
            Helper::Sound => reached.sound += 1,
            #[cfg(feature = "phone-keyboard")]
            Helper::Phone => reached.phone += 1,
        }
        reached.pictures += usize::from(picture);
        // As the event loop: the event, then the core's timed work and its
        // flush; an error from any of them ends the browser.
        let handled = handle(&mut core, event).and_then(|go| core.tick().and_then(|()| core.flush()).map(|()| go));
        assert_eq!(handled, Ok(true), "round {round}: a {helper:?}'s message ended the core");
        let described = format!("round {round}, a {helper:?}'s message");
        watch.check_timed(&core, &described);
        check_helpers(&core, &described);
        reached.areas += usize::from(core.decoded.values().any(|frame| frame.after != 0));
        if round % READ_INTERFACE_EVERY == 0 {
            while let Ok(chunk) = written.try_recv() {
                to_interface.take(&chunk);
            }
        }
    }
    core.to_interface.flush().unwrap();
    drop(core);
    // The writing thread ends once all is written, and its sink with it.
    while let Ok(chunk) = written.recv() {
        to_interface.take(&chunk);
    }
    assert!(to_interface.pending.is_empty(), "the core's last message to the interface was cut short");
    let to_helpers = watch.finish_read();
    // The rounds reached the core's handling of every helper, not only the
    // readers, and pictures with pick records among them.
    let Reached { decoder, fetcher, sound, pictures, areas, refused, no_helper, .. } = reached;
    let (messages, target_lists) = (to_interface.messages, to_interface.target_lists);
    assert!(
        decoder > 0 && fetcher > 0 && sound > 0 && pictures > 0 && areas > 0 && refused > 0 && target_lists > 0,
        "reached decoders {decoder}, fetchers {fetcher}, the sound helper {sound}, with {pictures} pictures and {areas} rounds after a rectangle laid; refused {refused}; \
         read with no helper running {no_helper}; sent the interface {messages} messages, {target_lists} target lists"
    );
    #[cfg(feature = "phone-keyboard")]
    assert!(reached.phone > 0, "the phone keyboard's messages reached the core {} times", reached.phone);
    assert!(to_interface.most_targets <= MAX_PICK_ORIGINS, "the interface was told {} targets", to_interface.most_targets);
    assert!(to_helpers > 0, "the core wrote its helpers nothing");
    let _ = std::fs::remove_dir_all(&folder);
}

/// Whether `bytes` is a decoder's picture message, by its reader.
fn is_picture(bytes: &[u8]) -> bool {
    let mut input = bytes;
    matches!(read_from_decoder(&mut input), Ok(Some(FromDecoder::Regis { pick: Some(_), .. })))
}

/// Finding P13-1 of the review of 3 December 2026 (TODO-7603 section 1
/// step 2): a pick record that names more drawings than `MAX_PICK_ORIGINS`,
/// held as if it had passed the decoder's reader, tells the interface of
/// the first `MAX_PICK_ORIGINS` targets and does not end the core. On the
/// code before, the interface's writer refused the targets, and
/// `Core::decoded` returned the error that ends the browser.
#[test]
fn a_pick_record_naming_too_many_drawings_does_not_end_the_core() {
    use super::super::test_support::Test;
    use protocol::regis::{MAX_PART_PACKED, PICTURE_PIXELS};
    /// The drawings the record names, past `MAX_PICK_ORIGINS`, and the
    /// pixels of each one's run, which cover a picture exactly.
    const DRAWINGS: usize = 2025;
    const RUN: usize = 256;
    const _: () = assert!(DRAWINGS * RUN == PICTURE_PIXELS && DRAWINGS > MAX_PICK_ORIGINS);
    let mut test = Test::new("pick-too-many-drawings");
    let language = PictureLanguage::Regis;
    let picture = RegisPicture {
        commits: 1,
        work: 0,
        language,
        palette: [[0; 3]; REGIS_COLOURS],
        number: 1,
        base: 0,
        area: RegisArea::first_band(language),
        packed: vec![0; MAX_PART_PACKED],
    };
    let pick = RegisPick {
        origins: vec![PickOrigin { drawing: 1, x: 0, y: 0 }],
        runs: (1..=DRAWINGS).map(|drawing| (u16::try_from(drawing).unwrap(), u16::try_from(RUN).unwrap())).collect(),
    };
    assert_eq!(test.core.decoded(1, FromDecoder::Regis { page: PAGE, sub: 0, picture, pick: Some(pick) }), Ok(()));
    let told: Vec<usize> = test
        .sent()
        .into_iter()
        .filter_map(|message| if let ToInterface::PictureTargets { targets, .. } = message { Some(targets.len()) } else { None })
        .collect();
    assert_eq!(told, [MAX_PICK_ORIGINS], "the first targets in reading order, as many as the interface takes");
}
