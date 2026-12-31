//! The decoder process itself: what the trusted core started it for, the
//! loop that feeds the engine a channel's bytes and sends the pages shown,
//! and the reader of a bookmark file. `main.rs` confines the process and
//! calls these.

use std::collections::BTreeMap;
use std::io::{self, BufReader, BufWriter, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::{Engine, Flashing, Rendered};
use protocol::ProtocolError;
use protocol::decoder::{FIRST_STORE_PAGES, FromDecoder, MAX_BOOKMARK_FILE, MAX_STORE_PAGES, ToDecoder, read_from_core, write_frame_to_core, write_to_core};
use protocol::script::FromScriptHost;
use protocol::script::relay::{DecoderInput, DecoderInputError, read_decoder_input};

/// Microseconds in a millisecond: the audio receiver keeps milliseconds.
const MICROSECONDS_PER_MILLISECOND: u64 = 1000;

type Output<'a> = BufWriter<io::StdoutLock<'a>>;

/// What the trusted core started the decoder for.
pub enum Mode {
    /// A channel, with a store of this many pages.
    Channel(usize),
    /// To read one bookmark file (decision 71).
    Bookmarks,
    /// To convert one picture to a page (`docs/picture-tools.md`).
    Picture,
    /// To check one font for pictures the viewer chose, and end (renderer
    /// parity PAR-35).
    Font,
    /// To draw one snapshot and end (REQ-6885).
    Snapshot,
}

/// The mode the trusted core asked for: a channel's store size,
/// `--store-pages N` from [`FIRST_STORE_PAGES`] to [`MAX_STORE_PAGES`], or
/// `--bookmarks`.
///
/// # Errors
/// The usage, when the arguments are none of these.
pub fn mode() -> Result<Mode, String> {
    let mut arguments = std::env::args().skip(1);
    match (arguments.next().as_deref(), arguments.next().map(|value| value.parse::<usize>())) {
        (None, _) => Ok(Mode::Channel(FIRST_STORE_PAGES)),
        (Some("--store-pages"), Some(Ok(pages))) if (FIRST_STORE_PAGES..=MAX_STORE_PAGES).contains(&pages) => Ok(Mode::Channel(pages)),
        (Some("--bookmarks"), None) => Ok(Mode::Bookmarks),
        // The one name the confinement reads the mode by (TODO-7601).
        (Some(confine::PICTURE_ARGUMENT), None) => Ok(Mode::Picture),
        (Some("--font"), None) => Ok(Mode::Font),
        (Some("--snapshot"), None) => Ok(Mode::Snapshot),
        _ => {
            Err(format!("usage: neoteletext-decoder [--store-pages {FIRST_STORE_PAGES} to {MAX_STORE_PAGES} | --bookmarks | --picture | --font | --snapshot]"))
        }
    }
}

/// Reads a bookmark file the trusted core sends as data, to its end, and
/// reports what it holds (decision 71).
///
/// # Errors
/// When the pipe fails, or the trusted core sends anything but the file.
pub fn read_bookmarks() -> Result<(), ProtocolError> {
    let mut input = BufReader::new(io::stdin().lock());
    let mut file: Vec<u8> = Vec::new();
    loop {
        match read_from_core(&mut input)? {
            Some(ToDecoder::Data(bytes)) => {
                if file.len().saturating_add(bytes.len()) > MAX_BOOKMARK_FILE {
                    return Err(ProtocolError::TooLong(file.len().saturating_add(bytes.len())));
                }
                file.extend_from_slice(&bytes);
            }
            Some(ToDecoder::End) => break,
            Some(_) => return Err(ProtocolError::BadValue("a bookmark reader takes only data")),
            None => return Ok(()),
        }
    }
    let mut output = BufWriter::new(io::stdout().lock());
    match crate::netscape::read(&file) {
        Ok(found) => {
            for entry in found.entries {
                write_to_core(&mut output, &FromDecoder::Bookmark(entry))?;
            }
            write_to_core(&mut output, &FromDecoder::BookmarksRead { skipped: found.skipped })?;
        }
        Err(not_read) => eprintln!("neoteletext-decoder: not a bookmark file this reader reads: {not_read:?}"),
    }
    output.flush()?;
    Ok(())
}

/// Converts one picture the trusted core sends: its choices, then the
/// picture as data to its end, at most the engine's `MAX_INPUT_BYTES`; then
/// sends the page made, or why there is none, and ends.
///
/// # Errors
/// When the pipe fails, or the trusted core sends anything else.
pub fn convert_picture() -> Result<(), ProtocolError> {
    let mut input = BufReader::new(io::stdin().lock());
    let Some(ToDecoder::Picture(choice)) = read_from_core(&mut input)? else {
        return Err(ProtocolError::BadValue("a picture converter takes its choices first"));
    };
    let mut picture: Vec<u8> = Vec::new();
    loop {
        match read_from_core(&mut input)? {
            Some(ToDecoder::Data(bytes)) => {
                if picture.len().saturating_add(bytes.len()) > neoteletext_picture::MAX_INPUT_BYTES {
                    return Err(ProtocolError::TooLong(picture.len().saturating_add(bytes.len())));
                }
                picture.extend_from_slice(&bytes);
            }
            Some(ToDecoder::End) => break,
            Some(_) => return Err(ProtocolError::BadValue("a picture converter takes only data after its choices")),
            None => return Ok(()),
        }
    }
    let mut output = BufWriter::new(io::stdout().lock());
    let converted = crate::picture::converted(&picture, choice);
    write_to_core(&mut output, &converted)?;
    // The picture's ReGIS and NAPLPS follow a page made (renderer parity
    // PAR-36 item 2).
    if matches!(converted, FromDecoder::PictureConverted { .. }) {
        output.flush()?;
        for written in crate::picture::outputs(&picture, choice) {
            write_to_core(&mut output, &written)?;
        }
    }
    output.flush()?;
    Ok(())
}

/// Checks one font for pictures the trusted core sends in parts (renderer
/// parity PAR-35) with its renderer's parser, says whether it parsed, and
/// ends: the trusted core keeps only a font that did, to give to every
/// channel's decoder.
///
/// # Errors
/// When the pipe fails, or the trusted core sends anything else.
pub fn check_font() -> Result<(), ProtocolError> {
    let mut input = BufReader::new(io::stdin().lock());
    let mut parts = crate::fonts::FontParts::default();
    loop {
        match read_from_core(&mut input)? {
            Some(ToDecoder::PictureFont(part)) => {
                if let Some((language, taken)) = parts.take(&part) {
                    let mut output = BufWriter::new(io::stdout().lock());
                    write_to_core(&mut output, &FromDecoder::FontChecked { language, refusal: taken.err() })?;
                    output.flush()?;
                    return Ok(());
                }
            }
            Some(_) => return Err(ProtocolError::BadValue("a font checker takes only a font's parts")),
            None => return Ok(()),
        }
    }
}

/// The receiver's figures as the protocol carries them: each saturates at
/// the field's bound, which no receiver this process builds reaches.
fn audio_receiver(limits: neoteletext_audio::ReceiverLimits) -> protocol::decoder::AudioReceiver {
    let figure = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
    protocol::decoder::AudioReceiver {
        store_bytes: figure(limits.store_bytes),
        objects: figure(limits.objects),
        records_in_flight: figure(limits.records_in_flight),
    }
}

/// A channel's decoder, with a store of `store_pages`: it reads the
/// channel's bytes and requests from the trusted core and sends back which
/// pages arrived and the pages shown, until the channel closes. Its first
/// message says it is confined, as `main.rs` has made it.
///
/// # Errors
/// When the pipe fails or a message from the trusted core is malformed.
#[allow(clippy::too_many_lines, reason = "the one loop that takes every message of the pipe in its order, each arm a line or two")]
pub fn run(store_pages: usize) -> Result<(), ProtocolError> {
    let mut output = BufWriter::new(io::stdout().lock());
    // Before it reads anything, so the trusted core can tell a decoder
    // that could not start from one its channel's data ended (finding
    // F-12).
    write_to_core(&mut output, &FromDecoder::Confined)?;
    output.flush()?;
    let mut engine = Engine::with_store(store_pages);
    // The timed test's settings, for its figures before DEC-6580 (RULE-66).
    #[cfg(feature = "timed-test")]
    let mut held = timed::Held::new(&mut engine);
    write_to_core(&mut output, &FromDecoder::AudioReceiver(audio_receiver(engine.audio_limits())))?;
    let mut showing: Vec<u16> = Vec::new();
    // The clock the pages on screen were last drawn with.
    let mut shown_clock = None;
    // The last frame sent of each page shown, so an unchanged page is
    // never sent again.
    let mut sent: BTreeMap<u16, Rendered> = BTreeMap::new();
    // A page's worth of room for the next render, from the last frame not kept.
    let mut spare: Vec<u8> = Vec::new();
    let mut flashing = Flashing::default();
    // The parts of a font for pictures being received (PAR-35).
    let mut font_parts = crate::fonts::FontParts::default();
    // The pages on screen the trusted core was last told are missing.
    let mut missing: Vec<u16> = Vec::new();
    // The trusted core's messages are read on a thread of their own, so
    // the loop also wakes, by itself, for flash and for its sounds' clock:
    // it sleeps until a message, the next flash phase of a shown page
    // that flashes, or the audio receiver's next tick, whichever is first,
    // and with none of these, until a message (decision 47).
    let incoming = read_messages();

    // The paint point painted at in the last wake, and when on the
    // engine's own clock the painting began (RULE-98 item 5).
    let mut painting: Option<u64> = None;
    // A message read while rule messages were being taken, of another
    // kind, for the next turn of the loop.
    let mut waiting: Option<Received> = None;
    // The channel's scripts, which run in a script host of their own
    // (the script API's specification section 11.2; TODO-7293).
    let mut scripts = crate::scripts::Scripts::new();
    // RULE-66's hops: when the loop last woke, to mark a wake whose work
    // kept a message waiting.
    #[cfg(feature = "timed-test")]
    let mut woke = Instant::now();
    loop {
        // What the last message or deadline produced goes before waiting.
        output.flush()?;
        #[cfg(feature = "timed-test")]
        protocol::timed_test::flushed("decoder");
        #[cfg(feature = "timed-test")]
        timed::busy(woke);
        if let Some(began) = painting.take() {
            engine.painted(began);
        }
        // RULE-98 item 3: the clock moves toward the interface's frames
        // before the loop waits for the next tick.
        engine.slew_clock();
        let now = engine.now_us();
        // And for the scripts: the tick a step is due at, and the deadline
        // of a step that waits for its batch.
        let deadline = [next_deadline(&mut engine, &flashing, &showing, &sent, now), scripts.due_us(&engine)].into_iter().flatten().min();
        let woken = match waiting.take() {
            Some(message) => Woken::Message(Incoming::Core(message)),
            None => wait(&incoming, deadline, now),
        };
        let received = match woken {
            Woken::Message(Incoming::Core(message)) => Some(message),
            // The script host's message: its batch is applied and drawn
            // at once, as one frame.
            Woken::Message(Incoming::Link(message)) => {
                let outcome = scripts.received(message, &mut engine, &mut output)?;
                let mut drawing = Drawing {
                    showing: &showing,
                    shown_clock: &mut shown_clock,
                    sent: &mut sent,
                    spare: &mut spare,
                    flashing: &mut flashing,
                    missing: &mut missing,
                };
                script_outcome(&mut engine, &outcome, &mut drawing, &mut output)?;
                continue;
            }
            Woken::Deadline => {
                // RULE-98 item 5: how late the loop woke for a deadline it
                // waited for, so that it wakes that much before its paint
                // points.
                if let Some(at) = deadline.filter(|at| *at > now) {
                    engine.woke_late(engine.now_us().saturating_sub(at));
                }
                None
            }
            Woken::Ended => return Ok(()),
        };
        #[cfg(feature = "timed-test")]
        {
            woke = Instant::now();
            if let Some(Ok(Some(ToDecoder::RuleInput { sequence, .. }))) = &received {
                protocol::timed_test::mark("decoder", "input-taken", woke, format_args!("{sequence}"));
            }
        }
        // RULE-66's hops: how late the loop woke for its deadline.
        #[cfg(feature = "timed-test")]
        let woke_late_us = if received.is_none() { deadline.map(|deadline| engine.now_us().saturating_sub(deadline)) } else { None };
        #[cfg(feature = "timed-test")]
        let received = held.hold(&engine, received);
        {
            let mut drawing = Drawing {
                showing: &showing,
                shown_clock: &mut shown_clock,
                sent: &mut sent,
                spare: &mut spare,
                flashing: &mut flashing,
                missing: &mut missing,
            };
            script_sees(&mut scripts, received.as_ref(), &mut engine, &mut drawing, &mut output)?;
        }
        let received = take_rule_message(&mut engine, received, &mut output)?;
        // RULE-96: the rule messages already waiting behind it, an input
        // among them, are handled now too, before the tick's work and the
        // paint, up to the first message of another kind, which waits for
        // the next turn so that the order of the pipe is kept.
        while received.is_none() {
            let Ok(next) = incoming.try_recv().map(as_read) else { break };
            let mut drawing = Drawing {
                showing: &showing,
                shown_clock: &mut shown_clock,
                sent: &mut sent,
                spare: &mut spare,
                flashing: &mut flashing,
                missing: &mut missing,
            };
            let next = match next {
                Incoming::Core(next) => next,
                Incoming::Link(message) => {
                    let outcome = scripts.received(message, &mut engine, &mut output)?;
                    script_outcome(&mut engine, &outcome, &mut drawing, &mut output)?;
                    continue;
                }
            };
            script_sees(&mut scripts, Some(&next), &mut engine, &mut drawing, &mut output)?;
            #[cfg(feature = "timed-test")]
            if let Ok(Some(ToDecoder::RuleInput { sequence, .. })) = &next {
                protocol::timed_test::mark("decoder", "input-taken", Instant::now(), format_args!("{sequence}"));
            }
            #[cfg(feature = "timed-test")]
            let next = held.hold(&engine, Some(next));
            #[cfg(not(feature = "timed-test"))]
            let next = Some(next);
            if let Some(other) = take_rule_message(&mut engine, next, &mut output)? {
                waiting = Some(other);
                break;
            }
        }
        let now = engine.now_us();
        tick(&mut engine, now, &mut output)?;
        // The scripts' batches that waited for room under the output rate
        // or the NAPLPS drawing meter (REQ-7744) are applied and drawn
        // once there is room, as one frame each as they would have been
        // when they came.
        if let Some(outcome) = scripts.release_held(&mut engine, &mut output)? {
            let mut drawing = Drawing {
                showing: &showing,
                shown_clock: &mut shown_clock,
                sent: &mut sent,
                spare: &mut spare,
                flashing: &mut flashing,
                missing: &mut missing,
            };
            script_outcome(&mut engine, &outcome, &mut drawing, &mut output)?;
        }
        // A step of the scripts that is due is asked, and a script host
        // past its deadline is failed.
        scripts.wake(&mut engine, &mut output)?;
        #[cfg(feature = "timed-test")]
        held.release(&mut engine, now, &mut output)?;
        // RULE-65: what changed the picture is painted at the next paint
        // point, just before one of the interface's compositions, so that
        // every change before it costs one repaint; with no `FramePhase`
        // in force, at once.
        let paint = engine.paint_due();
        if paint {
            painting = Some(engine.real_us());
            // RULE-66's hops: the paint, how long after its paint point,
            // and how late the loop woke.
            #[cfg(feature = "timed-test")]
            if let Some(point) = engine.paint_point_real_us() {
                let real = engine.real_us();
                protocol::timed_test::mark(
                    "decoder",
                    "paint",
                    Instant::now(),
                    format_args!(
                        "after-point {} woke-late {}",
                        i64::try_from(real).unwrap_or(0).saturating_sub(i64::try_from(point).unwrap_or(0)),
                        woke_late_us.map_or(-1, |late| i64::try_from(late).unwrap_or(-1))
                    ),
                );
            }
            // The animation of the pages on screen, after the rules ran
            // (animation.md ANIM-22, page-rules.md RULE-65).
            let animated = animate(&mut engine, &showing, now, &mut output)?;
            #[cfg(feature = "timed-test")]
            protocol::timed_test::mark("decoder", "animated", Instant::now(), format_args!(""));
            draw(&engine, &animated, now, &mut sent, &mut spare, &mut flashing, &mut output)?;
            #[cfg(feature = "timed-test")]
            protocol::timed_test::mark("decoder", "drawn", Instant::now(), format_args!("{}", animated.len()));
        }
        let Some(message) = received else {
            // A deadline: the sounds' clock, and the flashing pages whose
            // phase has changed.
            send_sounds(&mut engine, &mut output)?;
            draw(&engine, &flashing.due(now, engine.config()), now, &mut sent, &mut spare, &mut flashing, &mut output)?;
            if paint {
                draw_regis(&mut engine, &showing, &sent, now, &mut output)?;
            }
            continue;
        };
        let Some(message) = message? else { return Ok(()) };
        let arrived = match message {
            ToDecoder::Data(bytes) => engine.feed(&bytes),
            ToDecoder::Whole { packets, pushed, more: false, bytes } => engine.feed_whole(packets, pushed, &bytes),
            ToDecoder::Whole { packets, pushed, more: true, bytes } => engine.feed_piece(packets, pushed, &bytes),
            ToDecoder::End => engine.finish(),
            ToDecoder::Showing(pages) => {
                sent.retain(|page, _| pages.contains(page));
                engine.keep_trackers(&pages);
                flashing.retain(&pages);
                showing = pages;
                engine.screen_changed();
                // A frame ends when its page stops being shown (ANIM-2).
                engine.animation_showing(&showing);
                let fresh: Vec<u16> = showing.iter().copied().filter(|page| !sent.contains_key(page)).collect();
                draw(&engine, &fresh, now, &mut sent, &mut spare, &mut flashing, &mut output)?;
                // A page that came on screen is sent its ReGIS or NAPLPS picture again.
                for page in &fresh {
                    engine.show_pictures_again(*page);
                }
                draw_regis(&mut engine, &showing, &sent, now, &mut output)?;
                say_missing(&engine, &showing, now, &mut missing, &mut output)?;
                continue;
            }
            ToDecoder::Close => {
                // Each context's one handling of `close`, and the script
                // host's end (section 3.1).
                scripts.shutdown(&mut output)?;
                output.flush()?;
                return Ok(());
            }
            // A script's bytes, what its contexts are told, and input only
            // a script is given (sections 11.2 and 12.5).
            ToDecoder::Script(order) => {
                let outcome = scripts.order(order, &mut engine, &mut output)?;
                let mut drawing = Drawing {
                    showing: &showing,
                    shown_clock: &mut shown_clock,
                    sent: &mut sent,
                    spare: &mut spare,
                    flashing: &mut flashing,
                    missing: &mut missing,
                };
                script_outcome(&mut engine, &outcome, &mut drawing, &mut output)?;
                continue;
            }
            // The developer console's Source tab asks the open page's
            // source (REQ-8161, REQ-8167): written now, as this decoder
            // draws the page, in parts, the last marked.
            ToDecoder::Source { generation, page } => {
                let mut source = crate::view_source::SourceWriter::new();
                if let Some(sub) = engine.page_source(page, &mut source) {
                    scripts.write_source(protocol::rules::PageSub::new(page, sub), &mut source);
                }
                for part in source.into_parts(generation) {
                    write_to_core(&mut output, &FromDecoder::Source(part))?;
                }
                output.flush()?;
                continue;
            }
            // A channel's decoder converts no picture: the trusted core
            // sends choices only to one started with `--picture`.
            ToDecoder::Picture(_) => return Err(ProtocolError::BadValue("a channel's decoder converts no picture")),
            ToDecoder::Region(region) => {
                engine.set_region(region);
                continue;
            }
            ToDecoder::Opened(page) => {
                engine.open_page(page);
                send_sounds(&mut engine, &mut output)?;
                continue;
            }
            // The open page's reveal, hold, mix or sub-page changed: drawn
            // again at once if on screen.
            ToDecoder::View(view) => {
                engine.set_view(view);
                if showing.contains(&view.page) {
                    draw(&engine, &[view.page], now, &mut sent, &mut spare, &mut flashing, &mut output)?;
                    // Released, the latest picture is shown at once (PAR-32).
                    draw_regis(&mut engine, &showing, &sent, now, &mut output)?;
                }
                continue;
            }
            // The sub-page list scrolled rows of a page into view.
            ToDecoder::SubPageRows { page, range } => {
                write_to_core(&mut output, &FromDecoder::SubPageRows { page, rows: engine.subpage_rows(page, range) })?;
                continue;
            }
            // What the viewer's pointer is doing to a ReGIS or NAPLPS
            // picture changed (REQ-6374; DEC-6638 item 2): repainted at
            // once if on screen and its budget allows. Only one of the two
            // holds the sub-page.
            ToDecoder::RegisViewer { page, sub, viewer } => {
                engine.regis().set_viewer(page, sub, viewer);
                engine.naplps().set_viewer(page, sub, viewer);
                // Nothing arrived; what is owed is drawn below, as after data.
                Vec::new()
            }
            // The viewer's setting "Paint drawings gradually" (ANIM-15):
            // off, what was being painted gradually is whole at the next
            // draw, below.
            ToDecoder::PaintGradually(gradual) => {
                engine.set_paint_gradually(gradual);
                Vec::new()
            }
            // Whether the view's sound reaches the viewer (RULE-27): a
            // change the page's rules read from their next handling on.
            ToDecoder::SoundHeard(heard) => {
                engine.set_sound_heard(heard);
                continue;
            }
            // A part of the font the viewer chose for pictures (PAR-35):
            // whole, it is in force for every new terminal of its language,
            // or refused with the parser's message and the font in force
            // kept; the trusted core is told which.
            ToDecoder::PictureFont(part) => {
                if let Some(taken) = font_parts.take(&part) {
                    write_to_core(&mut output, &crate::fonts::apply(&mut engine, taken))?;
                }
                continue;
            }
            // Every page on screen is drawn again: its flash stops or
            // starts (renderer parity PAR-33).
            // Only a decoder started in snapshot mode draws a snapshot
            // (REQ-6885): a tab's decoder told to is told wrongly, and ends.
            ToDecoder::Snapshot { .. } => return Err(ProtocolError::BadValue("a snapshot asked of a tab's decoder")),
            ToDecoder::ReducedMotion(reduced) => {
                engine.set_reduced_motion(reduced);
                let pages = showing.clone();
                draw(&engine, &pages, now, &mut sent, &mut spare, &mut flashing, &mut output)?;
                draw_regis(&mut engine, &showing, &sent, now, &mut output)?;
                continue;
            }
            // The viewer's input for the open page's rule table, its
            // metered values and a state query (RULE-52, RULE-33,
            // RULE-47): each waits for the next tick.
            // Taken above, as each is read.
            ToDecoder::RuleInput { .. }
            | ToDecoder::Metered { .. }
            | ToDecoder::RulesQuery { .. }
            | ToDecoder::RulesPage(_)
            | ToDecoder::ConnectionEnded
            | ToDecoder::CueHeard { .. }
            | ToDecoder::SoundRefused { .. }
            | ToDecoder::RenderShare(_)
            | ToDecoder::FramePhase(_) => continue,
            // The look under the pointer changed: drawn again at once.
            #[cfg(feature = "links")]
            ToDecoder::Look { page, look } => {
                engine.set_look(page, look);
                if showing.contains(&page) {
                    draw(&engine, &[page], now, &mut sent, &mut spare, &mut flashing, &mut output)?;
                }
                continue;
            }
            // Built without links, the decoder draws no look; the message
            // exists when another crate of the build turned links on.
            #[cfg(not(feature = "links"))]
            #[allow(unreachable_patterns, reason = "reachable only when the protocol has links and this crate does not")]
            _ => continue,
        };
        // What the page files just read say of their scripts (sections
        // 12.4 to 12.6): one that is named and not held is asked for.
        for (page, sub, name) in engine.take_script_names() {
            if sub <= neoteletext_rules::limits::LAST_SUBCODE {
                let outcome = scripts.page_file_names(protocol::rules::PageSub::new(page, sub), name, &mut engine, &mut output)?;
                let mut drawing = Drawing {
                    showing: &showing,
                    shown_clock: &mut shown_clock,
                    sent: &mut sent,
                    spare: &mut spare,
                    flashing: &mut flashing,
                    missing: &mut missing,
                };
                script_outcome(&mut engine, &outcome, &mut drawing, &mut output)?;
            }
        }
        report(&mut engine, &arrived, &mut output)?;
        let pages = changed_pages(&mut engine, &showing, &mut shown_clock, &mut output)?;
        draw(&engine, &pages, now, &mut sent, &mut spare, &mut flashing, &mut output)?;
        if paint {
            draw_regis(&mut engine, &showing, &sent, now, &mut output)?;
        }
        say_missing(&engine, &showing, now, &mut missing, &mut output)?;
    }
}

/// When the loop next wakes by itself: the next flash phase of a shown
/// page that flashes, the audio receiver's next tick, a ReGIS picture whose
/// repaint its budget held back (REQ-6380), the open page's next tick
/// while it has a rule table (page-rules.md RULE-58), or the next tick the
/// animation of a page on screen is due at (animation.md ANIM-1),
/// whichever is first.
/// RULE-96: a message of the open page's rule table, an input above all,
/// is handled the moment it is read, before a record waiting, a repaint or
/// a tick, and what it produced (a group's sound commands first) is
/// written and flushed at once. Any other message is given back.
fn take_rule_message(engine: &mut Engine, received: Option<Received>, output: &mut Output<'_>) -> Result<Option<Received>, ProtocolError> {
    let Some(Ok(Some(message))) = received else { return Ok(received) };
    match engine.rule_message(message) {
        Ok(produced) => {
            write_rule_messages(&produced, output)?;
            Ok(None)
        }
        Err(other) => Ok(Some(Ok(Some(other)))),
    }
}

/// Writes what the rule table produced, and flushes it: a group's sound
/// commands leave before any other work (RULE-96).
fn write_rule_messages(produced: &[FromDecoder], output: &mut Output<'_>) -> Result<(), ProtocolError> {
    for message in produced {
        write_to_core(output, message)?;
    }
    output.flush()?;
    // RULE-66: when the decoder wrote a local sound's MIDI message.
    #[cfg(feature = "timed-test")]
    for message in produced {
        if let FromDecoder::Audio(protocol::audio::Audio::LocalMidi { status, data1, .. }) = message {
            protocol::timed_test::mark("decoder", "local-midi", Instant::now(), format_args!("{status:02X} {data1}"));
        }
    }
    Ok(())
}

/// The timed test's settings in the decoder (RULE-66), only in its own
/// build.
#[cfg(feature = "timed-test")]
mod timed {
    use super::{Engine, Output, ProtocolError, Received, ToDecoder, write_rule_messages};

    /// "Events held for the tick": each input event waits for the tick
    /// due when it arrived, and is handled only after that tick's step,
    /// as before DEC-6580 item 1, so its sound and its picture both wait.
    pub(super) struct Held {
        on: bool,
        waiting: Vec<(u64, ToDecoder)>,
    }

    /// A wake whose work took longer than this is marked: a third of a
    /// hop's two milliseconds in RULE-64.
    const BUSY_MICROSECONDS: u128 = 300;

    /// Marks the wake at `woke` when its work took longer than
    /// [`BUSY_MICROSECONDS`], so that a message read meanwhile is seen to
    /// have waited for it.
    pub(super) fn busy(woke: std::time::Instant) {
        let took = woke.elapsed().as_micros();
        if took > BUSY_MICROSECONDS {
            protocol::timed_test::mark("decoder", "busy-wake", woke, format_args!("{took}"));
        }
    }

    impl Held {
        /// The settings read; "the tick left unlocked" set on the engine.
        pub(super) fn new(engine: &mut Engine) -> Self {
            if protocol::timed_test::setting(protocol::timed_test::UNLOCKED) {
                engine.leave_unlocked();
            }
            Self { on: protocol::timed_test::setting(protocol::timed_test::EVENTS_AT_THE_TICK), waiting: Vec::new() }
        }

        /// Keeps an input event for the tick, when the setting is on.
        pub(super) fn hold(&mut self, engine: &Engine, received: Option<Received>) -> Option<Received> {
            match received {
                Some(Ok(Some(message @ ToDecoder::RuleInput { .. }))) if self.on => {
                    let due = engine.rules_due_us().unwrap_or_else(|| engine.now_us());
                    self.waiting.push((due, message));
                    None
                }
                other => other,
            }
        }

        /// Hands each kept event whose tick has run to the evaluator.
        pub(super) fn release(&mut self, engine: &mut Engine, now_us: u64, output: &mut Output<'_>) -> Result<(), ProtocolError> {
            while self.waiting.first().is_some_and(|(due, _)| *due <= now_us) {
                let (_, message) = self.waiting.remove(0);
                if let Ok(produced) = engine.rule_message(message) {
                    write_rule_messages(&produced, output)?;
                }
            }
            Ok(())
        }
    }
}

fn next_deadline(engine: &mut Engine, flashing: &Flashing, showing: &[u16], sent: &BTreeMap<u16, Rendered>, now: u64) -> Option<u64> {
    let audio = engine.next_audio_tick_ms().map(|ms| ms.saturating_mul(MICROSECONDS_PER_MILLISECOND));
    // A repaint owed waits for the next paint point (RULE-65).
    let paint = engine.next_paint_us();
    let at_paint = |due: Option<u64>| due.map(|due| paint.map_or(due, |paint| due.max(paint)));
    let animation = at_paint(engine.animation_due_us(showing, now));
    let regis = at_paint(regis_owed(engine, showing, sent, now));
    [flashing.next_us(now, engine.config()), audio, regis, engine.rules_due_us(), animation].into_iter().flatten().min()
}

/// What every wake does first: the sounds' clock, then the open page's
/// rule table for each tick due. What its rules produced is written at
/// once: a `midi` action's message is on its way to the sound helper
/// before this wake draws anything (RULE-64).
fn tick(engine: &mut Engine, now_us: u64, output: &mut Output<'_>) -> Result<(), ProtocolError> {
    engine.tick_audio(now_us.checked_div(MICROSECONDS_PER_MILLISECOND).unwrap_or(0));
    let produced = engine.run_rules(now_us);
    if produced.is_empty() {
        return Ok(());
    }
    write_rule_messages(&produced, output)
}

/// The pages on screen to draw again after data arrived: a shown page is
/// drawn again only when its reception moved, or data every page may draw
/// from changed, or the clock every page shows moved on from
/// `shown_clock` (the engine's decision E.121), or its sprites or its
/// animation state changed (animation.md ANIM-6). The trusted core is
/// told when the store is full.
fn changed_pages(
    engine: &mut Engine,
    showing: &[u16],
    shown_clock: &mut Option<[u8; neoteletext_core::consts::CLOCK_BYTES]>,
    output: &mut Output<'_>,
) -> Result<Vec<u16>, ProtocolError> {
    let changed = engine.take_changed();
    if engine.take_store_full() {
        write_to_core(output, &FromDecoder::StoreFull)?;
    }
    let clock = engine.latest_clock();
    let ticked = clock != *shown_clock;
    *shown_clock = clock;
    let animated = engine.take_animated(showing);
    Ok(showing.iter().copied().filter(|page| ticked || changed.everything || changed.pages.contains(page) || animated.contains(page)).collect())
}

/// Brings the animation of the pages on screen to the tick due at
/// `now_us` (animation.md ANIM-1, ANIM-22): cycles, the paint rate, WAIT
/// and BLINK, and the frames that end by the clock (ANIM-2), whose pages
/// are reported as arrived. It runs after the open page's rules, so that
/// what a rule changed is painted in the tick that ran it (page-rules.md
/// RULE-65). The teletext pages on screen to draw again: those that
/// arrived and those whose sprites or animation state changed.
fn animate(engine: &mut Engine, showing: &[u16], now_us: u64, output: &mut Output<'_>) -> Result<Vec<u16>, ProtocolError> {
    let late = engine.animation_step(showing, now_us);
    report(engine, &late, output)?;
    let mut pages: Vec<u16> = showing.iter().copied().filter(|page| late.iter().any(|(arrived, _)| arrived == page)).collect();
    pages.extend(engine.take_animated(showing));
    Ok(pages)
}

/// The sub-page of a page on screen whose teletext page was drawn, if one
/// was: the sub-page whose ReGIS picture is shown.
fn shown_subpage(sent: &BTreeMap<u16, Rendered>, page: u16) -> Option<u16> {
    sent.get(&page).map(|rendered| rendered.subpages.shown)
}

/// When the earliest repaint owed to a ReGIS or NAPLPS picture on screen
/// may be made: a NAPLPS picture's repaints are held to a meter as a
/// ReGIS picture's are (security review of 3 December 2026, P11-3).
fn regis_owed(engine: &mut Engine, showing: &[u16], sent: &BTreeMap<u16, Rendered>, now_us: u64) -> Option<u64> {
    // A held picture is owed nothing until its release (PAR-32).
    let mut owed = None;
    for &page in showing {
        if engine.held(page) {
            continue;
        }
        let sub = shown_subpage(sent, page);
        let due = engine.regis().owed_us(page, sub, now_us);
        let naplps = engine.naplps().owed_us(page, sub, now_us);
        owed = [owed, due, naplps].into_iter().flatten().min();
    }
    owed
}

/// Sends the picture of each page on screen that the channel draws in
/// ReGIS, when what it shows changed (DEC-6335) and its repaint budget
/// allows (REQ-6380): of the sub-page whose teletext page was drawn, or
/// with none drawn the page's first with any.
fn draw_regis(engine: &mut Engine, showing: &[u16], sent: &BTreeMap<u16, Rendered>, now_us: u64, output: &mut Output<'_>) -> Result<(), ProtocolError> {
    for &page in showing {
        let (regis, naplps) = engine.take_pictures(page, shown_subpage(sent, page), now_us);
        if let Some(drawn) = regis {
            // RULE-66's hops: the repaint written, and the areas it holds.
            #[cfg(feature = "timed-test")]
            {
                let area =
                    |picture: &protocol::regis::RegisPicture| format!("{},{},{},{}", picture.area.x, picture.area.y, picture.area.width, picture.area.height);
                let areas: Vec<String> = core::iter::once(&drawn.picture).chain(&drawn.more).map(area).collect();
                protocol::timed_test::mark("decoder", "regis", Instant::now(), format_args!("{}", areas.join(";")));
                protocol::timed_test::owe_flush();
            }
            write_to_core(output, &FromDecoder::Regis { page: drawn.page, sub: drawn.sub, picture: drawn.picture, pick: drawn.pick })?;
            // The other areas of the same repaint, each a part of the one before (REQ-6399).
            for picture in drawn.more {
                write_to_core(output, &FromDecoder::Regis { page: drawn.page, sub: drawn.sub, picture, pick: None })?;
            }
        }
        // A page drawn in NAPLPS is sent the same way (DEC-6407).
        if let Some(drawn) = naplps {
            // The same hop for a NAPLPS repaint (TODO-8342 step 5).
            #[cfg(feature = "timed-test")]
            {
                protocol::timed_test::mark("decoder", "naplps", Instant::now(), format_args!(""));
                protocol::timed_test::owe_flush();
            }
            write_to_core(output, &FromDecoder::Regis { page: drawn.page, sub: drawn.sub, picture: drawn.picture, pick: drawn.pick })?;
            for picture in drawn.more {
                write_to_core(output, &FromDecoder::Regis { page: drawn.page, sub: drawn.sub, picture, pick: None })?;
            }
        }
    }
    Ok(())
}

/// Tells the trusted core which pages on screen have nothing to draw, when
/// that changed since `said`.
fn say_missing(engine: &Engine, showing: &[u16], now_us: u64, said: &mut Vec<u16>, output: &mut Output<'_>) -> Result<(), ProtocolError> {
    let missing = engine.missing(showing, now_us);
    if missing != *said {
        write_to_core(output, &FromDecoder::Missing(missing.clone()))?;
        *said = missing;
    }
    Ok(())
}

/// A message read from the trusted core: one, the end of its pipe, or an
/// error.
type Received = Result<Option<ToDecoder>, ProtocolError>;

/// What the decoder's input gave: the trusted core's own message, or one
/// of the script link, which the trusted core relays from the channel's
/// script host unread (`protocol::script::relay`).
enum Incoming {
    /// The trusted core's.
    Core(Received),
    /// The script host's, read whole, or why its reader refused it: the
    /// pipe then stands at the next message, and the scripts are stopped.
    Link(Result<FromScriptHost, ProtocolError>),
}

/// The loop's state for drawing pages, borrowed for what the scripts
/// changed.
struct Drawing<'a> {
    showing: &'a [u16],
    shown_clock: &'a mut Option<[u8; neoteletext_core::consts::CLOCK_BYTES]>,
    sent: &'a mut BTreeMap<u16, Rendered>,
    spare: &'a mut Vec<u8>,
    flashing: &'a mut Flashing,
    missing: &'a mut Vec<u16>,
}

/// Shows the scripts the messages of the trusted core that are theirs as
/// well as the rule table's: the open page, whose contexts begin and end
/// with it, and the viewer's input (the script API's specification
/// sections 3.1 and 4.6). The message itself goes on to the rule table.
fn script_sees(
    scripts: &mut crate::scripts::Scripts,
    received: Option<&Received>,
    engine: &mut Engine,
    drawing: &mut Drawing<'_>,
    output: &mut Output<'_>,
) -> Result<(), ProtocolError> {
    match received {
        Some(Ok(Some(ToDecoder::RulesPage(page)))) => {
            let outcome = scripts.page_opened(*page, engine, output)?;
            script_outcome(engine, &outcome, drawing, output)
        }
        Some(Ok(Some(ToDecoder::CueHeard { audio_channel, number }))) => scripts.cue(*audio_channel, *number, engine, output),
        Some(Ok(Some(ToDecoder::SoundRefused { audio_channel, device, what }))) => scripts.sound_refused(*audio_channel, *device, *what, engine, output),
        Some(Ok(Some(ToDecoder::RenderShare(share)))) => {
            scripts.render_share(*share);
            Ok(())
        }
        Some(Ok(Some(ToDecoder::RuleInput { page, sequence, input }))) => {
            scripts.input(*page, *sequence, input, engine, output)?;
            // A step for input leaves at once, as a rule's sound does
            // (RULE-96).
            output.flush()?;
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Sends what the scripts' last batch produced: its sounds, and the pages
/// it changed, reported and drawn as after a feed, before anything else
/// of the page is drawn (section 3.2: one atomic frame).
fn script_outcome(engine: &mut Engine, outcome: &crate::scripts::Outcome, drawing: &mut Drawing<'_>, output: &mut Output<'_>) -> Result<(), ProtocolError> {
    send_sounds(engine, output)?;
    if outcome.arrived.is_empty() && !outcome.applied {
        return Ok(());
    }
    let now = engine.now_us();
    report(engine, &outcome.arrived, output)?;
    let pages = changed_pages(engine, drawing.showing, drawing.shown_clock, output)?;
    draw(engine, &pages, now, drawing.sent, drawing.spare, drawing.flashing, output)?;
    // RULE-65, for a page's script (DEC-8074): when the decoder wrote the
    // pages a script's batch changed, which is the tick a meter segment
    // the script drew is shown in.
    #[cfg(feature = "timed-test")]
    if !outcome.arrived.is_empty() && !pages.is_empty() {
        protocol::timed_test::mark("decoder", "script-drew", Instant::now(), format_args!("{}", pages.len()));
    }
    draw_regis(engine, drawing.showing, drawing.sent, now, output)?;
    say_missing(engine, drawing.showing, now, drawing.missing, output)
}

/// What the loop woke for.
enum Woken {
    /// A message from the trusted core, or of the script link.
    Message(Incoming),
    /// The deadline passed first.
    Deadline,
    /// The reader of the trusted core's messages ended.
    Ended,
}

/// Reads the trusted core's messages on a thread of their own, until its
/// pipe ends or a message cannot be read.
fn read_messages() -> Receiver<(Incoming, Instant)> {
    let (messages, incoming) = mpsc::channel();
    std::thread::spawn(move || {
        let mut input = BufReader::new(io::stdin().lock());
        loop {
            // The script link's messages come among the trusted core's
            // (section 11.1); one of them that is refused is the script
            // host's fault, and the pipe goes on.
            let message = match read_decoder_input(&mut input) {
                Ok(Some(DecoderInput::Core(message))) => Incoming::Core(Ok(Some(message))),
                Ok(Some(DecoderInput::Link(message))) => Incoming::Link(Ok(message)),
                Ok(None) => Incoming::Core(Ok(None)),
                Err(DecoderInputError::Link(error)) => Incoming::Link(Err(error)),
                Err(DecoderInputError::Pipe(error)) => Incoming::Core(Err(error)),
            };
            // RULE-66's hops: when the input event was read from the pipe.
            #[cfg(feature = "timed-test")]
            if let Incoming::Core(Ok(Some(ToDecoder::RuleInput { sequence, .. }))) = &message {
                protocol::timed_test::mark("decoder", "input-read", Instant::now(), format_args!("{sequence}"));
            }
            let last = matches!(message, Incoming::Core(Ok(None) | Err(_)));
            if messages.send((message, Instant::now())).is_err() || last {
                return;
            }
        }
    });
    incoming
}

/// Waits for a message until `deadline` (microseconds by the engine's
/// clock, which reads `now`), or with none for as long as it takes.
fn wait(incoming: &Receiver<(Incoming, Instant)>, deadline: Option<u64>, now: u64) -> Woken {
    match deadline {
        Some(at) => match incoming.recv_timeout(Duration::from_micros(at.saturating_sub(now))) {
            Ok(read) => Woken::Message(as_read(read)),
            Err(RecvTimeoutError::Timeout) => Woken::Deadline,
            Err(RecvTimeoutError::Disconnected) => Woken::Ended,
        },
        None => incoming.recv().map_or(Woken::Ended, |read| Woken::Message(as_read(read))),
    }
}

/// A message as read from the pipe at `read_at`: the interface's frames
/// told relative to now rather than to its reading, so that the time it
/// waited for the loop is not counted against the display's phase
/// (RULE-98 item 2; DEC-6753). Any other message as it is.
fn as_read((message, read_at): (Incoming, Instant)) -> Incoming {
    match message {
        Incoming::Core(Ok(Some(ToDecoder::FramePhase(phase)))) => {
            let waited = u64::try_from(read_at.elapsed().as_micros()).unwrap_or(u64::MAX);
            Incoming::Core(Ok(Some(ToDecoder::FramePhase(
                protocol::rules::FramePhase::at(phase.period_us, u64::from(phase.next_in_us), waited).unwrap_or(phase),
            ))))
        }
        other => other,
    }
}

/// Sends what the bytes fed produced: the sounds, the pages that arrived,
/// the pages received again and the channel's log lines.
fn report(engine: &mut Engine, arrived: &[(u16, String)], output: &mut Output<'_>) -> Result<(), ProtocolError> {
    send_sounds(engine, output)?;
    // The drawing links of ReGIS sub-pages that arrived whole (REQ-6376).
    #[cfg(feature = "links")]
    for (page, sub, links) in engine.regis().take_links() {
        write_to_core(output, &FromDecoder::RegisLinks { page, sub, links })?;
    }
    for (page, title) in arrived {
        write_to_core(output, &FromDecoder::Arrived { page: *page, title: title.clone() })?;
    }
    // A picture's title that came after its page (TODO-6748).
    for (page, title) in engine.take_retitled() {
        write_to_core(output, &FromDecoder::PictureTitle { page, title })?;
    }
    let updated = engine.take_updated();
    for &page in &updated {
        write_to_core(output, &FromDecoder::Updated { page })?;
    }
    // The sub-pages of the pages that came, for the page list.
    let pages: Vec<u16> = arrived.iter().map(|(page, _)| *page).chain(updated).collect();
    for (page, count) in engine.subpage_changes(&pages) {
        write_to_core(output, &FromDecoder::SubPageCount { page, count })?;
    }
    for log in engine.take_logs() {
        write_to_core(output, &FromDecoder::ChannelLog { level: log.level, page: log.page, text: log.text })?;
    }
    Ok(())
}

/// Draws `pages` at `now_us` and sends those that changed: a page's links
/// go before its image, so the trusted core has them for the image when it
/// arrives (`hyperlinks.md` section 8.1).
fn draw(
    engine: &Engine,
    pages: &[u16],
    now_us: u64,
    sent: &mut BTreeMap<u16, Rendered>,
    spare: &mut Vec<u8>,
    flashing: &mut Flashing,
    output: &mut Output<'_>,
) -> Result<(), ProtocolError> {
    for &page in pages {
        // Rendered into the room kept from the last frame not sent, over
        // the page's last frame sent: only the rows that changed since.
        let last = sent.get(&page).map(|last| last.indices.as_slice());
        let Some(rendered) = engine.render_over(page, now_us, last, core::mem::take(spare)) else { continue };
        flashing.drawn(page, &rendered);
        let before = sent.get(&page);
        // What changed of the image: the engine's damage says which dots
        // may differ from the frame it was drawn over, the last sent, and
        // only those are compared; the rest of the page is neither compared
        // nor sent (TODO-6563 item 3). A page sent first, or in other
        // colours, goes whole.
        let image = match before {
            None => Image::Whole,
            Some(before) if before.palette != rendered.palette || before.screen != rendered.screen => Image::Whole,
            Some(before) => changed_areas(before, &rendered, &rendered.damage).map_or(Image::Same, Image::Areas),
        };
        let new_image = !matches!(image, Image::Same);
        #[cfg(feature = "links")]
        let same_links = before.map(|before| &before.links) == Some(&rendered.links);
        #[cfg(not(feature = "links"))]
        let same_links = true;
        if !new_image && same_links && before.is_some_and(|before| before.subpages == rendered.subpages && before.flash == rendered.flash) {
            *spare = rendered.indices;
            continue;
        }
        #[cfg(feature = "links")]
        if !same_links {
            let links = rendered.links.clone();
            let message = FromDecoder::Links {
                page,
                with_image: new_image,
                candidates: links.candidates,
                numbers: links.numbers,
                controls: links.controls,
                fastext: links.fastext,
            };
            write_to_core(output, &message)?;
        }
        if before.map(|before| before.subpages) != Some(rendered.subpages) {
            write_to_core(output, &FromDecoder::SubPages { page, step: rendered.subpages })?;
        }
        // The same hop for a teletext frame (TODO-8342 step 5).
        #[cfg(feature = "timed-test")]
        if !matches!(image, Image::Same) {
            protocol::timed_test::mark("decoder", "teletext", Instant::now(), format_args!(""));
            protocol::timed_test::owe_flush();
        }
        match image {
            Image::Same => {}
            // ANIM-5: only the rectangles that changed, one a band
            // (DEC-8358), laid by the trusted core over the frame last sent
            // of the page in the same colours.
            Image::Areas((areas, indices)) => {
                let message = FromDecoder::FrameAreas { page, palette: rendered.palette.clone(), screen: rendered.screen, areas, indices };
                write_to_core(output, &message)?;
            }
            Image::Whole => write_frame_to_core(output, page, &rendered.palette, rendered.screen, &rendered.indices)?,
        }
        if let Some(replaced) = sent.insert(page, rendered) {
            *spare = replaced.indices;
        }
    }
    Ok(())
}

/// What of a page's image is sent.
enum Image {
    /// Nothing: its dots are those last sent.
    Same,
    /// The rectangles that changed, one a band, and their dots in turn.
    Areas((Vec<protocol::decoder::PageArea>, Vec<u8>)),
    /// The whole page: its first frame, or one in other colours.
    Whole,
}

/// The rectangles of `after` that differ from `before`, one in each band
/// of a text row (DEC-8358), looked for only within `damage`, the dots
/// the engine says may differ (each row's changed span, TODO-8375), and
/// their dots, band by band;
/// none when no dot differs (animation.md ANIM-5). Both are whole pages in
/// the same palette and screen colour. Sprites spread over a page are so
/// sent as a few small rectangles, not the one that holds them all.
fn changed_areas(before: &Rendered, after: &Rendered, damage: &protocol::frame::Bands) -> Option<(Vec<protocol::decoder::PageArea>, Vec<u8>)> {
    if before.indices.len() != after.indices.len() {
        return None;
    }
    let mut bands = protocol::frame::Bands::default();
    for damage in damage.areas() {
        if !damage.fits() {
            return None;
        }
        let left = usize::from(damage.x);
        for row in 0..usize::from(damage.height) {
            let range = damage.row(row)?;
            let (was, now) = (before.indices.get(range.clone())?, after.indices.get(range)?);
            if was == now {
                continue;
            }
            let Some(first) = was.iter().zip(now).position(|(was, now)| was != now) else { continue };
            let last = was.iter().zip(now).rposition(|(was, now)| was != now).unwrap_or(first);
            bands.add(protocol::decoder::PageArea {
                x: u16::try_from(left.saturating_add(first)).ok()?,
                y: damage.y.checked_add(u16::try_from(row).ok()?)?,
                width: u16::try_from(last.saturating_sub(first).saturating_add(1)).ok()?,
                height: 1,
            });
        }
    }
    if bands.is_empty() {
        return None;
    }
    let areas: Vec<protocol::decoder::PageArea> = bands.areas().collect();
    let mut dots = Vec::with_capacity(areas.iter().map(|area| area.dots()).sum());
    for area in &areas {
        for row in 0..usize::from(area.height) {
            dots.extend_from_slice(after.indices.get(area.row(row)?)?);
        }
    }
    Some((areas, dots))
}

/// Sends the voice operations the audio receiver produced, and the
/// channel's records for its input found.
fn send_sounds(engine: &mut Engine, output: &mut Output<'_>) -> Result<(), ProtocolError> {
    for audio in engine.take_sounds() {
        // RULE-66, for a page's script (DEC-8074): when the decoder wrote
        // a script's local sound's MIDI message.
        #[cfg(feature = "timed-test")]
        let note = if let protocol::audio::Audio::LocalMidi { status, data1, .. } = &audio { Some((*status, *data1)) } else { None };
        write_to_core(output, &FromDecoder::Audio(audio))?;
        #[cfg(feature = "timed-test")]
        if let Some((status, data1)) = note {
            protocol::timed_test::mark("decoder", "local-midi", Instant::now(), format_args!("{status:02X} {data1}"));
        }
    }
    #[cfg(feature = "interaction")]
    {
        let input = engine.take_input();
        for body in input.cursors {
            write_to_core(output, &FromDecoder::Cursor { body })?;
        }
        for body in input.controls {
            write_to_core(output, &FromDecoder::InputControl { body })?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::arithmetic_side_effects, clippy::naive_bytecount, reason = "a test")]
mod tests {
    use super::*;

    fn rendered(indices: Vec<u8>) -> Rendered {
        Rendered {
            palette: vec![[0, 0, 0], [255, 255, 255]],
            screen: 0,
            indices,
            damage: protocol::frame::Bands::whole(),
            flash: None,
            #[cfg(feature = "links")]
            links: crate::Found::default(),
            subpages: protocol::subpages::SubPageStep::default(),
        }
    }

    /// RULE-98 item 2 (DEC-6753): the interface's frames are told relative
    /// to when the pipe's reader read them, not to when the loop takes
    /// them, so the time they waited for the loop does not make the paint
    /// points late; other messages are as they were read.
    #[test]
    fn the_frames_are_told_from_their_reading() {
        let phase = protocol::rules::FramePhase { period_us: 16_667, next_in_us: 10_000 };
        let read_at = Instant::now().checked_sub(Duration::from_millis(3)).unwrap();
        let Incoming::Core(Ok(Some(ToDecoder::FramePhase(told)))) = as_read((Incoming::Core(Ok(Some(ToDecoder::FramePhase(phase)))), read_at)) else {
            panic!("a phase")
        };
        // Three milliseconds and the moments of this test since its reading.
        assert!((6_000..=7_000).contains(&told.next_in_us), "{told:?}");
        assert!(matches!(as_read((Incoming::Core(Ok(Some(ToDecoder::End))), read_at)), Incoming::Core(Ok(Some(ToDecoder::End)))));
    }

    /// ANIM-5, TODO-6563 item 3: a one-cell change sends a frame of that
    /// cell's rectangle alone, found by comparing only within the engine's
    /// damage: a change outside the damage is not looked for, and a damage
    /// whose dots are as they were sends nothing.
    #[test]
    fn a_one_cell_change_sends_that_cells_rectangle() {
        use protocol::frame::{Bands, PageArea};
        let width = usize::from(interface_core::canvas::PAGE_WIDTH);
        let before = rendered(vec![0; protocol::frame::PAGE_DOTS]);
        // The cell at column 3, row 2: 12 dots by 20 from (36, 40).
        let mut dots = before.indices.clone();
        for y in 40..60 {
            for x in 36..48 {
                dots[y * width + x] = 1;
            }
        }
        dots[45 * width + 40] = 0;
        let after = rendered(dots);
        let cell = PageArea { x: 36, y: 40, width: 12, height: 20 };
        let (areas, indices) = changed_areas(&before, &after, &Bands::whole()).unwrap();
        assert_eq!(areas, [cell]);
        assert_eq!(indices.len(), 240);
        assert_eq!(indices.iter().filter(|&&index| index == 1).count(), 239, "the cell's dots as drawn");
        let row = PageArea { x: 0, y: 40, width: 480, height: 20 };
        assert_eq!(changed_areas(&before, &after, &Bands::of(row)).map(|(areas, _)| areas), Some(vec![cell]), "within the engine's damage, the same rectangle");
        let elsewhere = PageArea { x: 0, y: 100, width: 480, height: 20 };
        assert_eq!(changed_areas(&before, &after, &Bands::of(elsewhere)), None, "only the damage is compared");
        assert_eq!(changed_areas(&after, &after, &Bands::of(row)), None, "a damage drawn as it was sends nothing");
    }

    /// DEC-8358: two cells changed far apart, as two sprites moving at the
    /// top and the foot of a page, send their two rectangles, one in each
    /// band, not the rectangle from one to the other.
    #[test]
    fn changes_far_apart_send_a_rectangle_each() {
        use protocol::frame::{Bands, PageArea};
        let width = usize::from(interface_core::canvas::PAGE_WIDTH);
        let before = rendered(vec![0; protocol::frame::PAGE_DOTS]);
        let mut dots = before.indices.clone();
        let cells = [PageArea { x: 36, y: 40, width: 12, height: 20 }, PageArea { x: 420, y: 460, width: 24, height: 20 }];
        for cell in cells {
            for y in usize::from(cell.y)..usize::from(cell.y + cell.height) {
                dots[y * width + usize::from(cell.x)..y * width + usize::from(cell.x + cell.width)].fill(1);
            }
        }
        let (areas, indices) = changed_areas(&before, &rendered(dots), &Bands::whole()).unwrap();
        assert_eq!(areas, cells, "a rectangle a band");
        assert_eq!(indices, vec![1; 240 + 480], "only their dots");
    }
}
