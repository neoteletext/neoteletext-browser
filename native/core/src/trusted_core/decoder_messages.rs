//! What a decoder says, untrusted (`architecture.md` section 6): pages
//! arrived and changed, frames checked and sent, links, sub-pages, typing
//! and sound.

use interface_core::canvas::PageKey;
use protocol::console::{ConsoleTab, Level};
use protocol::decoder::FromDecoder;
use protocol::{ToInterface, clean};

use super::Core;

/// What a line of the channel's log that names no page starts with.
pub(super) const CHANNEL_LOG_LABEL: &str = "channel: ";

impl Core {
    #[allow(clippy::too_many_lines, reason = "one arm a message a decoder sends, each a line or two")]
    pub(super) fn decoded(&mut self, channel: u32, message: FromDecoder) -> Result<(), String> {
        #[cfg(feature = "timed-test")]
        timed_marks(&message);
        let active = self.active_channel();
        match message {
            // Its first message: an end from now on is not a failure to
            // start (finding F-12). Only the channel's current decoder's
            // messages reach here.
            FromDecoder::Confined => {
                if let Some(decoder) = self.decoders.get_mut(&channel) {
                    decoder.hear();
                }
            }
            // Published in the channel's Log tab (the engine's REQ-AUD-017).
            FromDecoder::AudioReceiver(receiver) => self.note(Level::Info, Some(channel), &neoteletext::console::audio_receiver_line(&receiver)),
            FromDecoder::StoreFull => self.grow_decoder(channel)?,
            // The open page's rule table (page-rules.md RULE-52).
            message @ (FromDecoder::RulesOpen(_)
            | FromDecoder::Report(_)
            | FromDecoder::PageState { .. }
            | FromDecoder::RulesFault { .. }
            | FromDecoder::RuleCounters(_)) => self.rules_decoded(channel, message)?,
            #[cfg(feature = "interaction")]
            FromDecoder::Missing(pages) => self.wall_missing(channel, pages)?,
            #[cfg(not(feature = "interaction"))]
            FromDecoder::Missing(_) => {}
            // The channel's own log, for its author: in its Log tab only,
            // cleaned and marked as the channel's (decision 70).
            FromDecoder::ChannelLog { level, page, text } => self.channel_log(channel, level, page, &text),
            // A channel's decoder took a font for pictures, or refused it (PAR-35).
            FromDecoder::FontChecked { refusal, .. } => self.font_taken(channel, refusal.as_deref()),
            // The channel's scripts (script-api.md sections 4.6 and 11.2).
            FromDecoder::Script(report) => self.script_reported(channel, report)?,
            // Only a decoder started to read bookmarks reports them, only
            // one started to convert a picture makes one, and only one
            // started in snapshot mode draws a snapshot (REQ-6885): from a
            // channel's they change nothing.
            FromDecoder::Bookmark(_)
            | FromDecoder::BookmarksRead { .. }
            | FromDecoder::PictureConverted { .. }
            | FromDecoder::PictureRefused(_)
            | FromDecoder::PictureOutput { .. }
            | FromDecoder::SnapshotSource(_)
            | FromDecoder::SnapshotDrawn { .. }
            | FromDecoder::SnapshotRefused { .. } => {
                self.log(
                    Level::Warning,
                    Some(channel),
                    "the channel's decoder reported bookmarks, a converted picture or a snapshot, which it may not; ignored",
                );
            }
            FromDecoder::Arrived { page, title } => {
                self.source_changed(channel, page);
                self.arrived(channel, page, &title)?;
            }
            // The open page's source, asked for the console's Source tab
            // (REQ-8167).
            FromDecoder::Source(part) => self.source_part(channel, part)?,
            FromDecoder::PictureTitle { page, title } => self.picture_titled(channel, page, &title)?,
            FromDecoder::Updated { page } => {
                self.source_changed(channel, page);
                let at = self.now();
                self.console.page(channel, false);
                self.console.add(channel, ConsoleTab::Pages, at, &format!("page {page:03X} changed"));
                if active == Some(channel) {
                    self.send(&ToInterface::Updated { channel, page })?;
                }
            }
            FromDecoder::Frame { page, palette, screen, indices } => {
                let key = PageKey { channel, page };
                self.decoded_serial = self.decoded_serial.wrapping_add(1);
                let serial = self.decoded_serial;
                // The frame read is kept as it is, not copied: it is what
                // rectangles are laid over and what windows are sent.
                self.decoded.insert(key, super::DecodedFrame { palette, screen, dots: indices, serial, after: 0 });
                self.frame(key, None)?;
            }
            FromDecoder::FrameAreas { page, palette, screen, areas, indices } => {
                self.frame_areas(PageKey { channel, page }, &palette, screen, &areas, &indices)?;
            }
            // A page drawn in ReGIS (DEC-6335): its pick record stays here,
            // for PICK, and its picture goes to the interface, which shows
            // it in the page's place.
            FromDecoder::Regis { page, sub, picture, pick } => {
                let key = PageKey { channel, page };
                self.regis.hold(key, sub, picture.commits, picture.language, pick);
                self.send(&ToInterface::Regis { key, picture })?;
                // The keyboard's targets follow the pick record (PAR-30).
                self.send_picture_targets(key)?;
                // What lies under a still pointer may have changed (REQ-6374 item 5).
                self.regis_repoint()?;
            }
            // The drawings of a ReGIS sub-page that are links (REQ-6376):
            // decided as every link is, and the pointer's place looked at again.
            #[cfg(feature = "links")]
            FromDecoder::RegisLinks { page, sub, links } => {
                let (key, now) = (PageKey { channel, page }, self.now());
                self.with_channel(channel, |table, link_channel| table.found_drawings(key, sub, &links, link_channel, now));
                // Which targets are links, and so marked, changed (PAR-30).
                self.send_picture_targets(key)?;
                self.regis_repoint()?;
            }
            #[cfg(feature = "links")]
            FromDecoder::Links { page, with_image, candidates, numbers, controls, fastext } => {
                let key = PageKey { channel, page };
                self.links.found(key, candidates, numbers, controls, fastext);
                if !with_image {
                    self.redecide(key)?;
                    self.send_controls()?;
                }
            }
            FromDecoder::SubPages { page, step } => self.subpages(PageKey { channel, page }, step)?,
            FromDecoder::SubPageCount { page, count } => {
                let changed = self.channel_subpages(channel).and_then(|subpages| subpages.stored(page, count));
                if let Some(count) = changed
                    && active == Some(channel)
                {
                    self.send(&ToInterface::SubPageCount { channel, page, count })?;
                }
            }
            // The rows the sub-page list asked for, from what the decoder
            // holds, in answer to the request passed to it.
            FromDecoder::SubPageRows { page, rows } => self.rows_from_decoder(PageKey { channel, page }, rows)?,
            #[cfg(feature = "interaction")]
            FromDecoder::Cursor { body } => {
                let sends = self.typing.cursor(channel, body);
                self.deliver_typing(sends)?;
            }
            #[cfg(feature = "interaction")]
            FromDecoder::InputControl { body } => {
                let sends = self.typing.control(channel, &body, self.now_us());
                self.deliver_typing(sends)?;
            }
            FromDecoder::Audio(audio) => {
                let now_us = self.now_us();
                if let Some(message) = self.hearing.decoded(channel, audio, now_us) {
                    self.tell_sound(&message);
                }
                // What the budget of sound commands dropped is told as
                // fault 10 for the open page (RULE-52 item 5). A script is
                // told of each refusal (script-api.md section 3.5.10, event
                // 25): commands past the budget, and a play of a sound the
                // ledger refused to hold; the tab's console says which sound
                // and why (TODO-6446), so no refusal is silent.
                let refused = self.hearing.take_refused(channel);
                if refused.commands_dropped != 0 {
                    self.sound_commands_dropped(channel, refused.commands_dropped)?;
                }
                for (audio_channel, device, what) in refused.devices {
                    self.tell(channel, protocol::decoder::ToDecoder::SoundRefused { audio_channel, device, what });
                }
                for refusal in refused.held {
                    self.channel_log(channel, Level::Warning, None, &refusal.sentence());
                }
            }
        }
        Ok(())
    }

    /// A line of the channel's log, at `level`, of `page` if it names one,
    /// held to the decoder's bound for a log line of its own.
    pub(super) fn channel_log(&mut self, channel: u32, level: Level, page: Option<u16>, text: &str) {
        self.channel_log_within(channel, level, page, text, protocol::decoder::MAX_CHANNEL_LOG);
    }

    /// A line of the channel's log held to `most` bytes, for a line whose
    /// writer bounds it otherwise: a script's line is the script host's
    /// `MAX_LOG_CHARS`, which the decoder's bound would cut.
    pub(super) fn channel_log_within(&mut self, channel: u32, level: Level, page: Option<u16>, text: &str, most: usize) {
        let text = clean(text, most);
        let line = match page {
            Some(page) => format!("channel, page {page:03X}: {text}"),
            None => format!("{CHANNEL_LOG_LABEL}{text}"),
        };
        let at = self.now();
        self.console.log(Some(channel), level, at, &line);
    }

    /// A page of `channel` arrived, with its title: said in the console,
    /// and to the interface when the channel is the active one.
    fn arrived(&mut self, channel: u32, page: u16, title: &str) -> Result<(), String> {
        let active = self.active_channel();
        let Some(tab) = self.session.tabs.iter_mut().find(|tab| tab.channel.id == channel) else { return Ok(()) };
        let title = tab.channel.arrived(page, title);
        if let Some(title) = &title {
            let at = self.now();
            self.console.page(channel, true);
            self.console.add(channel, ConsoleTab::Pages, at, &format!("page {page:03X} arrived: {title}"));
        }
        if let Some(title) = title
            && active == Some(channel)
        {
            self.send(&ToInterface::Page { channel, page, title })?;
            // A number on a page shown becomes a link once its page exists.
            #[cfg(feature = "links")]
            self.redecide_channel(channel)?;
        }
        Ok(())
    }

    /// A page that has arrived has a picture's title (DEC-6638 item 3,
    /// TODO-6748): it names the page in the page list in place of a title
    /// from its rows, never in place of the program's index's.
    pub(super) fn picture_titled(&mut self, channel: u32, page: u16, title: &str) -> Result<(), String> {
        let active = self.active_channel();
        let Some(tab) = self.session.tabs.iter_mut().find(|tab| tab.channel.id == channel) else { return Ok(()) };
        let Some(title) = tab.channel.picture_titled(page, title) else { return Ok(()) };
        let at = self.now();
        self.console.add(channel, ConsoleTab::Pages, at, &format!("page {page:03X} is titled: {title}"));
        if active == Some(channel) {
            self.send(&ToInterface::Page { channel, page, title })?;
        }
        Ok(())
    }

    /// A page's image, the frame the decoder last sent of `key` as the
    /// trusted core holds it, made by laying `area` over the one before or
    /// come whole: sent when it is new and its page's interval is up.
    fn frame(&mut self, key: PageKey, areas: Option<protocol::frame::Bands>) -> Result<(), String> {
        let Some(current) = self.decoded.get(&key) else { return Ok(()) };
        match self.frames.accept(key, current.current(), areas, std::time::Instant::now()) {
            Some((version, image)) => self.send_frame(key, version, image)?,
            // The same image again, or one held until its page's
            // interval is up: only its links may have changed.
            #[cfg(feature = "links")]
            None => self.redecide(key)?,
            #[cfg(not(feature = "links"))]
            None => {}
        }
        // Its Fastext keys may lead elsewhere now.
        self.send_controls()
    }

    /// ANIM-5 and DEC-8358: the rectangles of a page that changed, one a
    /// band, laid in place over the frame the decoder last sent of it; a
    /// change with no such frame, or in other colours, or whose rectangles
    /// are not a change as sent or do not fit their dots, is the decoder's
    /// fault and is dropped whole.
    fn frame_areas(&mut self, key: PageKey, palette: &[[u8; 3]], screen: u8, areas: &[protocol::frame::PageArea], indices: &[u8]) -> Result<(), String> {
        let serial = self.decoded_serial.wrapping_add(1);
        let laid = self.decoded.get_mut(&key).filter(|held| held.palette == palette && held.screen == screen).is_some_and(|held| {
            let before = held.serial;
            let laid = lay_areas(&mut held.dots, areas, indices);
            if laid {
                held.after = before;
                held.serial = serial;
            }
            laid
        });
        if !laid {
            self.note(Level::Warning, Some(key.channel), &format!("page {:03X}: changed rectangles of no frame held, or outside it, dropped", key.page));
            return Ok(());
        }
        self.decoded_serial = serial;
        let mut bands = protocol::frame::Bands::default();
        for area in areas {
            bands.add(*area);
        }
        self.frame(key, Some(bands))
    }

    /// Sends a page's frame to the interface (`architecture.md` section 10).
    pub(super) fn send_frame(&mut self, key: PageKey, version: u32, image: Vec<u8>) -> Result<(), String> {
        // The image's links first, so the interface has them when the
        // image arrives (`hyperlinks.md` section 8.1).
        #[cfg(feature = "links")]
        self.links_of_image(key, version)?;
        self.send(&ToInterface::Frame { key, version, image })?;
        self.page_ready(key)?;
        // The page drew: its tab's visit is recorded (requirement 20.1).
        self.record_pending(key.channel)
    }
}

/// Lays `indices`, the dots of each of `areas` row by row, the areas in
/// turn, over a page's `dots`, in place; false, and nothing laid, unless
/// the areas are a change as sent (`frame::areas_sent`: 1 to 25, each in
/// the page and within one band, their bands rising, so none overlaps) and
/// the indices fill them exactly. The protocol's reader checked both, and
/// that the indices are the palette's own; they are checked again here
/// because a rectangle laid outside its area would overdraw what it does
/// not own.
fn lay_areas(dots: &mut [u8], areas: &[protocol::frame::PageArea], indices: &[u8]) -> bool {
    if !protocol::frame::areas_sent(areas)
        || indices.len() != areas.iter().map(|area| area.dots()).sum::<usize>()
        || dots.len() != protocol::frame::PageArea::WHOLE.dots()
    {
        return false;
    }
    let mut rest = indices;
    for area in areas {
        let Some((own, after)) = rest.split_at_checked(area.dots()) else { return false };
        for (row, line) in own.chunks_exact(usize::from(area.width)).enumerate() {
            let Some(place) = area.row(row).and_then(|range| dots.get_mut(range)) else { return false };
            place.copy_from_slice(line);
        }
        rest = after;
    }
    true
}

/// RULE-66's hops (page-rules.md): when the trusted core's thread took a
/// repaint, a teletext frame or a `LocalMidi`, whose flush is then marked; and a rule's
/// report, the moment RULE-65's level reaches the trusted core, with its
/// rule and whether it is a firing.
#[cfg(feature = "timed-test")]
fn timed_marks(message: &FromDecoder) {
    if let FromDecoder::Report(report) = message {
        let fired = if matches!(report.what, protocol::rules::Reported::Fired) { "fired" } else { "other" };
        protocol::timed_test::mark("core", "report-read", std::time::Instant::now(), format_args!("{} {fired}", report.rule));
        return;
    }
    let now = std::time::Instant::now();
    match message {
        FromDecoder::Regis { picture, .. } => {
            let area = picture.area;
            protocol::timed_test::mark("core", "regis-read", now, format_args!("{},{},{},{}", area.x, area.y, area.width, area.height));
            protocol::timed_test::owe_flush();
        }
        FromDecoder::Frame { .. } | FromDecoder::FrameAreas { .. } => {
            protocol::timed_test::mark("core", "teletext-read", now, format_args!(""));
            protocol::timed_test::owe_flush();
        }
        FromDecoder::Audio(protocol::audio::Audio::LocalMidi { status, data1, .. }) => {
            protocol::timed_test::mark("core", "local-midi-read", now, format_args!("{status:02X} {data1}"));
            protocol::timed_test::owe_flush();
        }
        _ => {}
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::arithmetic_side_effects, clippy::naive_bytecount, reason = "a test")]
mod area_tests {
    use super::super::test_support::test_core;
    use super::*;

    /// ANIM-5 and DEC-8358: changed rectangles are laid over the frame the
    /// decoder last sent of the page, and dropped when there is none or its
    /// colours are other.
    #[test]
    fn a_changed_rectangle_is_laid_over_the_frame_held() {
        let mut core = test_core();
        let palette = vec![[0, 0, 0], [255, 255, 255]];
        let key = PageKey { channel: 1, page: 0x100 };
        let areas = vec![protocol::decoder::PageArea { x: 36, y: 40, width: 12, height: 20 }];
        core.decoded(1, FromDecoder::FrameAreas { page: 0x100, palette: palette.clone(), screen: 0, areas: areas.clone(), indices: vec![1; 240] }).unwrap();
        assert!(!core.decoded.contains_key(&key), "no frame to lay it over");
        core.decoded(1, FromDecoder::Frame { page: 0x100, palette: palette.clone(), screen: 0, indices: vec![0; protocol::frame::PAGE_DOTS] }).unwrap();
        core.decoded(1, FromDecoder::FrameAreas { page: 0x100, palette: palette.clone(), screen: 0, areas: areas.clone(), indices: vec![1; 240] }).unwrap();
        let width = usize::from(interface_core::canvas::PAGE_WIDTH);
        let dots = &core.decoded[&key].dots;
        assert_eq!(dots.iter().filter(|&&dot| dot == 1).count(), 240);
        assert!((40..60).all(|y| (36..48).all(|x| dots[y * width + x] == 1)), "in its place");
        let other = vec![[0, 0, 0], [255, 0, 0]];
        core.decoded(1, FromDecoder::FrameAreas { page: 0x100, palette: other, screen: 0, areas, indices: vec![0; 240] }).unwrap();
        assert_eq!(core.decoded[&key].dots.iter().filter(|&&dot| dot == 1).count(), 240, "other colours are not laid over it");
    }

    /// TODO-6563 item 3 and DEC-8358: the trusted core checks again that
    /// each rectangle lies within the page and its band, that their bands
    /// rise, and that the dots fill them, and lays nothing of a change that
    /// breaks any, so no rectangle overdraws what it does not own.
    #[test]
    fn a_rectangle_outside_the_page_lays_nothing() {
        let mut dots = vec![0; protocol::frame::PAGE_DOTS];
        let width = interface_core::canvas::PAGE_WIDTH;
        let off_right = protocol::frame::PageArea { x: width - 6, y: 0, width: 12, height: 20 };
        assert!(!lay_areas(&mut dots, &[off_right], &[1; 240]), "past the right edge");
        let inside = protocol::frame::PageArea { x: 36, y: 40, width: 12, height: 20 };
        let below = protocol::frame::PageArea { x: 36, y: 60, width: 12, height: 20 };
        assert!(!lay_areas(&mut dots, &[inside], &[1; 239]), "too few dots");
        assert!(!lay_areas(&mut dots, &[inside], &[1; 241]), "too many dots");
        assert!(!lay_areas(&mut dots, &[below, inside], &[1; 480]), "bands out of order");
        assert!(!lay_areas(&mut dots, &[inside, inside], &[1; 480]), "one band twice");
        assert!(!lay_areas(&mut dots, &[protocol::frame::PageArea { y: 50, ..inside }], &[1; 240]), "across two bands");
        assert!(dots.iter().all(|&dot| dot == 0), "nothing laid");
        assert!(lay_areas(&mut dots, &[inside, below], &[1; 480]));
        assert_eq!(dots.iter().filter(|&&dot| dot == 1).count(), 480);
        let serial = {
            let mut core = test_core();
            let palette = vec![[0, 0, 0], [255, 255, 255]];
            core.decoded(1, FromDecoder::Frame { page: 0x100, palette, screen: 0, indices: vec![0; protocol::frame::PAGE_DOTS] }).unwrap();
            core.decoded[&PageKey { channel: 1, page: 0x100 }].serial
        };
        assert!(serial > 0, "a frame takes a serial of its own");
    }
}
