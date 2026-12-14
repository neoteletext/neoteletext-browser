//! The developer console's Source tab (`settings-home-console-proxy.md`
//! section 3.3, DEC-8160; `view-source-security.md`): the trusted core asks
//! the active channel's decoder for the open page's source while the tab
//! is shown, takes only the answer it asked for, cleans and bounds every
//! line, and relays it to the interface without keeping it (REQ-8167). It
//! keeps each channel's file lines, from its fetcher (REQ-8166), and adds
//! them after the decoder's.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use interface_core::canvas::PageKey;
use protocol::console::Level;
use protocol::decoder::{ToDecoder, View};
use protocol::source::{
    MAX_CHANNEL_FILE_LINES, MAX_SOURCE_BYTES, MAX_SOURCE_LINE, MAX_SOURCE_LINES, MAX_SOURCE_LINES_PER_MESSAGE, SourceKind, SourceLine, SourcePart, SourceUpdate,
};
use protocol::{ToInterface, clean};

use super::Core;

/// The least time between two requests of a page's source (REQ-8167 item
/// 2, `view-source-security.md` section 4.7): a page updated many times a
/// second, or an interface that asks without end, makes its decoder build
/// the source once a second at most, which is as often as a developer can
/// read it.
pub(super) const SOURCE_REFRESH_INTERVAL: Duration = Duration::from_secs(1);
/// How long an answer is waited for before another may be asked: a
/// decoder that never answers, because it stopped or is busy, holds the
/// tab no longer than this. A source is made in a few milliseconds; this
/// is a ceiling, not a wait.
const SOURCE_ANSWER_WAIT: Duration = Duration::from_secs(5);
/// What the tab says where the trusted core cut the source.
const CUT_NOTE: &str = "The source is cut here: it is longer than the console shows";
/// The channel file section's heading.
const CHANNEL_FILE_HEADING: &str = "Channel file: channel.ttx as the browser read it";

/// The Source tab's state in the trusted core.
#[derive(Debug, Default)]
pub(super) struct ViewSource {
    /// The interface shows the tab.
    shown: bool,
    /// The last request's number.
    generation: u32,
    /// The request whose answer is awaited.
    asked: Option<Asked>,
    /// The page and view the last request was of: another asks again.
    asked_of: Option<(PageKey, View)>,
    /// The open page changed since it was last asked for.
    stale: bool,
    /// When the last request was made.
    last_at: Option<Instant>,
    /// Each channel's file lines, cleaned, at most
    /// [`MAX_CHANNEL_FILE_LINES`] each, forgotten with the channel.
    channel_files: BTreeMap<u32, Vec<String>>,
}

/// A request in flight.
#[derive(Debug)]
struct Asked {
    generation: u32,
    key: PageKey,
    at: Instant,
    /// Lines and bytes passed on of its answer.
    lines: usize,
    bytes: usize,
    /// Nothing more of it is passed on: it was cut.
    cut: bool,
    /// Its first lines were sent, which replaced those shown.
    begun: bool,
}

impl Core {
    /// The interface shows the Source tab, or no longer does (REQ-8167
    /// item 1).
    pub(super) fn view_source(&mut self, shown: bool) {
        self.source.shown = shown;
        self.source.asked = None;
        self.source.asked_of = None;
        self.source.stale = shown;
        if shown {
            // The first look is asked at once; the interval holds only
            // for asking again.
            self.source.last_at = None;
            self.source_tick(Instant::now());
        }
    }

    /// The open page of the active tab, and its view: what a request is
    /// of.
    fn source_page(&self) -> Option<(PageKey, View)> {
        let channel = self.active_channel()?;
        let page = self.controls.open_page(channel)?;
        let key = PageKey { channel, page };
        Some((key, self.controls.view_of(key)))
    }

    /// Asks for the open page's source when it is due (REQ-8167 item 2):
    /// the tab shown, no answer awaited, the page, its sub-page or its
    /// reveal changed or the page updated, and the interval passed.
    pub(super) fn source_tick(&mut self, now: Instant) {
        if !self.source.shown {
            return;
        }
        if self.source.asked.as_ref().is_some_and(|asked| now.saturating_duration_since(asked.at) >= SOURCE_ANSWER_WAIT) {
            self.source.asked = None;
        }
        let Some((key, view)) = self.source_page() else { return };
        let changed = self.source.asked_of != Some((key, view)) || self.source.stale;
        let rested = self.source.last_at.is_none_or(|last| now.saturating_duration_since(last) >= SOURCE_REFRESH_INTERVAL);
        if !changed || !rested || self.source.asked.is_some() || !self.decoders.contains_key(&key.channel) {
            return;
        }
        self.source.generation = self.source.generation.wrapping_add(1);
        let generation = self.source.generation;
        self.source.asked = Some(Asked { generation, key, at: now, lines: 0, bytes: 0, cut: false, begun: false });
        self.source.asked_of = Some((key, view));
        self.source.stale = false;
        self.source.last_at = Some(now);
        self.tell(key.channel, ToDecoder::Source { generation, page: key.page });
    }

    /// The page `page` of `channel` arrived again or changed: its source
    /// is asked for again if it is the one shown.
    pub(super) fn source_changed(&mut self, channel: u32, page: u16) {
        if self.source.asked_of.is_some_and(|(key, _)| key == PageKey { channel, page }) {
            self.source.stale = true;
        }
    }

    /// A part of a page's source from `channel`'s decoder (REQ-8167 items 3
    /// and 4): taken only as the answer asked for, cleaned and bounded,
    /// relayed and not kept.
    pub(super) fn source_part(&mut self, channel: u32, part: SourcePart) -> Result<(), String> {
        let Some(asked) = self.source.asked.as_mut().filter(|asked| self.source.shown && asked.generation == part.generation && asked.key.channel == channel)
        else {
            // Unasked, of another request or of another channel: dropped
            // unread, which costs no more than its reading (section 4.4).
            return Ok(());
        };
        let key = asked.key;
        let mut lines = Vec::with_capacity(part.lines.len());
        for line in part.lines {
            if asked.cut {
                break;
            }
            let text = clean(&line.text, MAX_SOURCE_LINE);
            if asked.lines.saturating_add(2) > MAX_SOURCE_LINES || asked.bytes.saturating_add(text.len()).saturating_add(CUT_NOTE.len()) > MAX_SOURCE_BYTES {
                asked.cut = true;
                lines.push(SourceLine { kind: SourceKind::Note, text: CUT_NOTE.into() });
                break;
            }
            asked.lines = asked.lines.saturating_add(1);
            asked.bytes = asked.bytes.saturating_add(text.len());
            lines.push(SourceLine { kind: line.kind, text });
        }
        let replace = !asked.begun;
        asked.begun = true;
        let last = part.last;
        if last {
            self.source.asked = None;
            if let Some(file) = self.source.channel_files.get(&channel) {
                lines.push(SourceLine { kind: SourceKind::Heading, text: CHANNEL_FILE_HEADING.into() });
                lines.extend(file.iter().map(|text| SourceLine { kind: SourceKind::Text, text: text.clone() }));
            }
        }
        if lines.is_empty() && !replace {
            return Ok(());
        }
        let mut chunks = lines.chunks(MAX_SOURCE_LINES_PER_MESSAGE);
        let first = chunks.next().map(<[SourceLine]>::to_vec).unwrap_or_default();
        self.send(&ToInterface::Source(SourceUpdate { channel, page: key.page, replace, lines: first }))?;
        for chunk in chunks {
            self.send(&ToInterface::Source(SourceUpdate { channel, page: key.page, replace: false, lines: chunk.to_vec() }))?;
        }
        Ok(())
    }

    /// `channel`'s file as its fetcher read it (REQ-8166): cleaned, bounded
    /// and kept for the channel; the source is asked for again if it is
    /// the one shown.
    pub(super) fn channel_file(&mut self, channel: u32, lines: &[String]) {
        if lines.len() > MAX_CHANNEL_FILE_LINES {
            // The reader refuses more; were it to pass them, none is kept.
            self.log(Level::Warning, Some(channel), "the channel's fetcher sent too many channel file lines; ignored");
            return;
        }
        self.source.channel_files.insert(channel, lines.iter().map(|line| clean(line, MAX_SOURCE_LINE)).collect());
        if self.source.asked_of.is_some_and(|(key, _)| key.channel == channel) {
            self.source.stale = true;
        }
    }

    /// Forgets a closed channel's file.
    pub(super) fn forget_channel_file(&mut self, channel: u32) {
        self.source.channel_files.remove(&channel);
    }
}

// The decoder stand-in is a Unix program.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::trusted_core::test_support::{Test, decoder_watched};
    use protocol::decoder::read_from_core;

    fn part(generation: u32, last: bool, texts: &[&str]) -> SourcePart {
        SourcePart { generation, last, lines: texts.iter().map(|&text| SourceLine { kind: SourceKind::Text, text: text.into() }).collect() }
    }

    /// The requests the trusted core wrote to a decoder, sent as its loop
    /// sends them, at its flush.
    fn requests(core: &mut Core, written: &std::sync::mpsc::Receiver<Vec<u8>>) -> Vec<(u32, u16)> {
        assert_eq!(core.flush(), Ok(()), "the requests are written to the decoder");
        let mut bytes = Vec::new();
        while let Ok(chunk) = written.recv_timeout(Duration::from_millis(200)) {
            bytes.extend(chunk);
        }
        let mut input = bytes.as_slice();
        let mut found = Vec::new();
        while let Ok(Some(message)) = read_from_core(&mut input) {
            if let ToDecoder::Source { generation, page } = message {
                found.push((generation, page));
            }
        }
        found
    }

    fn sources(sent: Vec<ToInterface>) -> Vec<SourceUpdate> {
        sent.into_iter().filter_map(|message| if let ToInterface::Source(update) = message { Some(update) } else { None }).collect()
    }

    /// A test core with a tab whose page 100 is open, and its decoder's
    /// input read back.
    fn opened(name: &str) -> (Test, u32, std::sync::mpsc::Receiver<Vec<u8>>) {
        let mut test = Test::new(name);
        let channel = test.tab("https://example.invalid/teletext/", false);
        let written = decoder_watched(&mut test.core, channel);
        test.core.controls.open_for_test(PageKey { channel, page: 0x100 }, View { page: 0x100, ..View::default() });
        (test, channel, written)
    }

    /// REQ-8167 items 2 to 4: showing the tab asks the open page's source
    /// once; the answer is cleaned and relayed, and the channel file's
    /// lines follow it; a part of another request, of another channel or
    /// after the tab is left is dropped.
    #[test]
    fn the_source_is_asked_once_and_only_its_answer_is_relayed() {
        let (mut test, channel, written) = opened("source-asked");
        test.core.channel_file(channel, &["name: Demo\u{202e}".into()]);
        test.core.view_source(true);
        test.core.source_tick(Instant::now());
        let asked = requests(&mut test.core, &written);
        assert_eq!(asked, [(1, 0x100)], "one request, while it is unanswered");
        test.core.source_part(channel + 1, part(1, true, &["another channel's"])).unwrap();
        test.core.source_part(channel, part(2, true, &["another request's"])).unwrap();
        test.core.source_part(channel, part(1, false, &["01 [RED]Weather\u{200b}"])).unwrap();
        test.core.source_part(channel, part(1, true, &["02 end"])).unwrap();
        let updates = sources(test.sent());
        assert_eq!(updates.len(), 2);
        assert!(updates[0].replace && !updates[1].replace);
        let texts: Vec<&str> = updates.iter().flat_map(|update| update.lines.iter().map(|line| line.text.as_str())).collect();
        assert_eq!(texts, ["01 [RED]Weather", "02 end", CHANNEL_FILE_HEADING, "name: Demo"], "cleaned, in order, the channel file last");
        test.core.source_part(channel, part(1, true, &["again"])).unwrap();
        test.core.view_source(false);
        test.core.source_part(channel, part(1, true, &["after"])).unwrap();
        assert!(sources(test.sent()).is_empty(), "nothing after the answer's end, or once the tab is left");
    }

    /// REQ-8167 item 2: a reveal change asks again, but not within the
    /// interval; an update of the open page asks again once it has passed.
    #[test]
    fn a_change_asks_again_but_not_within_the_interval() {
        let (mut test, channel, written) = opened("source-again");
        test.core.view_source(true);
        test.core.source_part(channel, part(1, true, &["row"])).unwrap();
        let start = Instant::now();
        test.core.controls.open_for_test(PageKey { channel, page: 0x100 }, View { page: 0x100, reveal: true, ..View::default() });
        test.core.source_tick(start);
        assert_eq!(requests(&mut test.core, &written), [(1, 0x100)], "not again within the interval");
        let later = start + SOURCE_REFRESH_INTERVAL;
        test.core.source_tick(later);
        assert_eq!(requests(&mut test.core, &written), [(2, 0x100)], "the reveal change is asked for once the interval passed");
        test.core.source_part(channel, part(2, true, &["row"])).unwrap();
        test.core.source_tick(later + SOURCE_REFRESH_INTERVAL);
        assert_eq!(requests(&mut test.core, &written), [], "nothing changed, nothing asked");
        test.core.source_changed(channel, 0x100);
        test.core.source_tick(later + SOURCE_REFRESH_INTERVAL);
        assert_eq!(requests(&mut test.core, &written), [(3, 0x100)], "an update asks again");
    }

    /// REQ-8167 item 4: a decoder that sends more than the source's bound
    /// has its lines cut by the trusted core, with a note.
    #[test]
    fn a_flood_is_cut_with_a_note() {
        let (mut test, channel, _written) = opened("source-flood");
        test.core.view_source(true);
        let long = "x".repeat(MAX_SOURCE_LINE);
        let messages = MAX_SOURCE_BYTES / (MAX_SOURCE_LINE * MAX_SOURCE_LINES_PER_MESSAGE) + 2;
        for _ in 0..messages {
            let lines = vec![SourceLine { kind: SourceKind::Text, text: long.clone() }; MAX_SOURCE_LINES_PER_MESSAGE];
            test.core.source_part(channel, SourcePart { generation: 1, last: false, lines }).unwrap();
        }
        let lines: Vec<SourceLine> = sources(test.sent()).into_iter().flat_map(|update| update.lines).collect();
        let bytes: usize = lines.iter().map(|line| line.text.len()).sum();
        assert!(bytes <= MAX_SOURCE_BYTES, "{bytes} bytes relayed");
        assert_eq!(lines.last().map(|line| (line.kind, line.text.as_str())), Some((SourceKind::Note, CUT_NOTE)));
        assert_eq!(lines.iter().filter(|line| line.kind == SourceKind::Note).count(), 1, "one note, then nothing");
    }
}
