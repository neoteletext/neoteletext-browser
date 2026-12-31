//! One run (script-api.md section 16): the page is opened in the
//! decoder's engine, the scripts in the script library through
//! [`ScriptLink`], and the clock is stepped tick by tick. Nothing here
//! reads a file or the time of day; the wall clock is read only to time
//! each step for the report and, with `--pace`, to wait for the next
//! tick.
//!
//! A step is what the decoder would send (section 3.2): the tick, the
//! input events the input script places on it, and the reports. Its
//! batch is applied to the page ([`Screen`]), its sound operations to the
//! mixer ([`Speaker`]), its log lines to the log, and what the scripts
//! asked of the network goes to the [`Network`], whose answers are given
//! before the next step.
//!
//! Every message that crosses a process boundary in the browser crosses
//! the [`Wire`] (REQ-8058 part 1): the script link, through the decoder's
//! own end of it, the web client's requests and answers, the decoder's
//! messages to the trusted core, the trusted core's to the decoder and the
//! sound helper's both ways. A refusal on it ends the run with status 5,
//! [`Status::Broken`], naming the boundary, the message and the error, as
//! does anything that in the browser is a helper's error line.

use core::fmt::Write as _;
use core::time::Duration;
use std::time::Instant;

use neoteletext_script::{Engine, InProcess, LinkError, ScriptLink, Settings, TimeLimits, Watchdog};
use protocol::audio::Audio;
use protocol::decoder::script::{ChannelFacts, ScriptOrder, ScriptReport, SourcePiece};
use protocol::decoder::{FromDecoder, ToDecoder, View};
use protocol::rules::PageSub;
use protocol::script::batch::Batch;
use protocol::script::link::Asked;
use protocol::script::{
    ContextFlags, ContextId, ContextOpen, Event, EventKind, FailReason, Level, MAX_CYCLE_ENDS, MAX_SOUND_REPORTS, MAX_SOURCE_PIECE_BYTES, MAX_STEP_EVENTS,
    MAX_STEP_FAULTS, MAX_WATCHED_PAINTINGS, Renderer, SEED_BYTES, Step, StepFlags,
};
use protocol::sound::{FromSound, ToSound};

use crate::args::{Command, Options, Stop};
use crate::blobs::{Blob, find};
use crate::channel_files::{ChannelFiles, Outside};
use crate::files::{
    CHANNEL_FILE, CHANNEL_SCRIPT, Channel, FOLDER_SCRIPT, FROM_DISK, INPUT, PAGE_FILE_STEM, PAGE_SCRIPT, PAGE_SCRIPT_NAME, PAGE_T42, PAGE_TTI, channel,
};
use crate::input::{InputScript, Item, POINTER_ACTION_MASK};
use crate::limits::{DEFAULT_PAGE, FIXED_EPOCH_SECONDS, MAX_RUN_LOG_BYTES, SILENCE_HOLD_TICKS, SILENCE_PEAK};
use crate::network::Network;
use crate::report::{Budget, Report, Times, budget_file, sha256};
use crate::screen::{DEFAULT_LANGUAGE, Declared, Halt, Place, Screen};
use crate::sound::{Speaker, VIEW};
use crate::wire::{Broken, Wire};
use crate::{Failure, Status};
use decoder::scripts::manifest::{self, Manifest};
use neoteletext_script::limits::MAX_POINTER_OBJECTS;
use neoteletext_script::ops::PointerAction;
use protocol::decoder::script::PointerClaim;

/// The kept log.
pub const LOG_FILE: &str = "log.txt";
/// The kept budget.
pub const BUDGET_FILE: &str = "budget.json";
/// The kept sound.
pub const SOUND_FILE: &str = "sound.wav";
/// The report, as JSON and as text: never kept, since they hold times.
pub const REPORT_JSON: &str = "report.json";
/// See [`REPORT_JSON`].
pub const REPORT_TEXT: &str = "report.txt";
/// A recording the network made.
pub const RECORDING: &str = "network.recording";
/// The run's exit status, one ASCII digit.
pub const STATUS: &str = "status";
/// Why a run failed, for standard error.
pub const MESSAGE: &str = "message";

/// The name of the snapshot taken after `tick`'s step.
#[must_use]
pub fn snapshot_name(tick: u64) -> String {
    format!("tick-{tick:06}.png")
}

/// Whether `name` is a file a run keeps: one that `--expect` compares.
#[must_use]
pub fn is_kept(name: &str) -> bool {
    let snapshot = name
        .strip_prefix("tick-")
        .and_then(|rest| rest.strip_suffix(".png"))
        .is_some_and(|digits| digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_digit()));
    snapshot || matches!(name, LOG_FILE | BUDGET_FILE | SOUND_FILE)
}

/// What a run gives: its report and its files.
#[derive(Debug)]
pub struct Outcome {
    /// The report.
    pub report: Report,
    /// The files: those kept ([`is_kept`]), the two reports and a
    /// recording.
    pub files: Vec<Blob>,
}

const fn renderer_name(renderer: Renderer) -> &'static str {
    match renderer {
        Renderer::Teletext => "teletext",
        Renderer::Regis => "regis",
        Renderer::Naplps => "naplps",
    }
}

const fn context_name(context: ContextId) -> &'static str {
    match context {
        ContextId::Channel => "channel",
        ContextId::Page => "page",
    }
}

/// The bytes of a pointer event's payload before the things under it:
/// the pointer's id, the buttons held and its place within the thing,
/// four whole numbers.
const POINTER_FIXED_BYTES: usize = 4 * 4;
/// Where in that payload the place within the thing begins: after the
/// pointer's id and the buttons.
const POINTER_LOCAL_AT: usize = 2 * 4;
/// Where a wheel event's payload, as whole numbers, holds the pointer's x
/// and y and its place within the thing (the decoder's payload,
/// `decoder::scripts::events::wheel`: the pointer's id, x, y, local x,
/// local y).
const WHEEL_X: usize = 1;
const WHEEL_Y: usize = 2;
const WHEEL_LOCAL: core::ops::Range<usize> = 3..5;

/// The names of the log's levels, 0 to 4, as `console` names them.
const LEVEL_NAMES: [&str; 5] = ["debug", "log", "info", "warn", "error"];

/// A context's seed: SHA-256 of the run's seed text, a NUL and the
/// context's code, so that the two contexts' random numbers differ and
/// both follow `--seed` alone.
fn seed(text: &str, context: ContextId) -> [u8; SEED_BYTES] {
    let mut hashed = ring::digest::Context::new(&ring::digest::SHA256);
    hashed.update(text.as_bytes());
    hashed.update(&[0, context.code()]);
    let mut seed = [0_u8; SEED_BYTES];
    for (to, from) in seed.iter_mut().zip(hashed.finish().as_ref()) {
        *to = *from;
    }
    seed
}

/// How an error's stack names a place in the script library's prelude,
/// before the line and column.
const PRELUDE_PLACE: &str = "(nt:prelude:";

/// A log line with each place in the prelude (`(nt:prelude:LINE:COLUMN)`
/// in an error's stack) written without its line and column. Those are
/// the library's own and move with every change to the prelude; a kept
/// log is to change when its page's behaviour does. A place in the
/// page's own script is left whole.
fn without_prelude_places(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once(PRELUDE_PLACE) {
        out.push_str(before);
        out.push_str("(nt:prelude");
        // Past the line and the column, to the closing bracket.
        let numbers = after.find(|character: char| !(character.is_ascii_digit() || character == ':')).unwrap_or(after.len());
        rest = after.get(numbers..).unwrap_or_default();
    }
    out.push_str(rest);
    out
}

/// The run's log: lines kept to a bound, the rest counted.
#[derive(Default)]
struct Log {
    text: String,
    lines: u64,
    dropped: u64,
}

impl Log {
    fn line(&mut self, tick: u64, who: &str, level: &str, text: &str) {
        let text = &without_prelude_places(text);
        if self.text.len().saturating_add(text.len()) > MAX_RUN_LOG_BYTES {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        self.lines = self.lines.saturating_add(1);
        let _ = writeln!(self.text, "{tick:06} {who} {level} {text}");
    }

    fn runner(&mut self, tick: u64, text: &str) {
        self.line(tick, "runner", "note", text);
    }
}

/// What the files given say the run is of.
struct Subject {
    place: Place,
    channel: Option<Channel>,
    /// The page file's bytes, and whether it is a file of packets (a
    /// `.t42` file) rather than a TTI file.
    page_file: Option<(Vec<u8>, bool)>,
    from_disk: bool,
}

fn subject(options: &Options, blobs: &[Blob]) -> Result<Subject, Failure> {
    let read = match find(blobs, CHANNEL_FILE) {
        Some(bytes) => Some(channel(bytes, &options.channel_url)?),
        None => None,
    };
    // A page file opened by itself is the page its name says.
    let named = find(blobs, PAGE_FILE_STEM)
        .and_then(|stem| core::str::from_utf8(stem).ok())
        .and_then(|stem| u16::from_str_radix(stem, 16).ok())
        .filter(|page| neoteletext_core::types::PageAddress::from_mpp(*page).is_some());
    let page = options.page.map(|(page, _)| page).or(named).or(read.as_ref().map(|read| read.initial_page)).unwrap_or(DEFAULT_PAGE);
    let subcode = options.page.and_then(|(_, subcode)| subcode);
    let page_file = [PAGE_TTI, PAGE_T42].into_iter().find_map(|name| find(blobs, name).map(|bytes| (bytes.to_vec(), name == PAGE_T42)));
    Ok(Subject {
        // With a page file and no sub-page named, the first the file
        // holds; a JavaScript page has the sub-code 0, no sub-pages.
        place: Place { page, subcode: subcode.unwrap_or(if page_file.is_some() { neoteletext_core::limits::SUBCODE_ANY } else { 0 }) },
        channel: read,
        page_file,
        from_disk: find(blobs, FROM_DISK).is_some(),
    })
}

/// A script to run: its file name and its bytes.
type Script<'a> = (String, &'a [u8]);

/// The scripts of the page shown, the page-level one and the
/// channel-level one, as the engine's readers name them (section 12):
/// the page file's own reference (`in_page_file`, its `JS` line or
/// `SCRIPT_REF` record as the decoder read it) before the channel file's
/// entry for exactly that page and sub-code, by the engine's rule
/// (`neoteletext_web::scripts::chosen`); and the channel file's
/// `scripts.channel`. Each is a file of the channel's folder. A run
/// whose target is one script has that script for its page.
fn scripts<'a>(subject: &Subject, place: Place, in_page_file: Option<&str>, blobs: &'a [Blob]) -> Result<(Option<Script<'a>>, Option<Script<'a>>), Failure> {
    use neoteletext_core::types::ScriptName;
    let direct = |blob: &str, name_blob: &str, fallback: &str| {
        find(blobs, blob).map(|source| (find(blobs, name_blob).and_then(|name| core::str::from_utf8(name).ok()).unwrap_or(fallback).to_owned(), source))
    };
    let named = |name: &str| -> Result<Script<'a>, Failure> {
        find(blobs, &format!("{FOLDER_SCRIPT}{name}"))
            .map(|source| (name.to_owned(), source))
            .ok_or_else(|| Failure::usage(format!("{name}: the channel names this script, and its folder holds no such file")))
    };
    let parsed = |name: Option<&str>| name.and_then(|name| ScriptName::parse(name.as_bytes()));
    let in_channel_file = subject.channel.as_ref().and_then(|channel| channel.page_script(place.page, place.subcode));
    let chosen = neoteletext_web::scripts::chosen(parsed(in_page_file), parsed(in_channel_file));
    let page = match direct(PAGE_SCRIPT, PAGE_SCRIPT_NAME, "page.js") {
        Some(script) => Some(script),
        None => chosen.map(|name| named(name.as_str())).transpose()?,
    };
    let channel = match direct(CHANNEL_SCRIPT, "", "channel.js") {
        Some(script) => Some(script),
        None => subject.channel.as_ref().and_then(|channel| channel.channel_script.as_deref()).map(named).transpose()?,
    };
    Ok((page, channel))
}

/// The scripts the readers name for the page and the channel that were
/// not given, read from the channel's files, each held to the bound a
/// script has; those that cannot be read are left out, and
/// [`scripts`] says so.
fn missing_scripts(subject: &Subject, place: Place, in_page_file: Option<&str>, blobs: &[Blob], files: &mut dyn ChannelFiles) -> Vec<Blob> {
    use neoteletext_core::types::ScriptName;
    let parsed = |name: Option<&str>| name.and_then(|name| ScriptName::parse(name.as_bytes()));
    let in_channel_file = subject.channel.as_ref().and_then(|channel| channel.page_script(place.page, place.subcode));
    let page = neoteletext_web::scripts::chosen(parsed(in_page_file), parsed(in_channel_file)).map(|name| name.as_str().to_owned());
    let channel = subject.channel.as_ref().and_then(|channel| channel.channel_script.clone());
    let mut fetched: Vec<Blob> = Vec::new();
    for name in [page, channel].into_iter().flatten() {
        let blob = format!("{FOLDER_SCRIPT}{name}");
        if find(blobs, &blob).is_some() || fetched.iter().any(|(held, _)| *held == blob) {
            continue;
        }
        if let Some(source) = crate::channel_files::read_whole(files, &name, protocol::script::MAX_SCRIPT_BYTES) {
            fetched.push((blob, source));
        }
    }
    fetched
}

/// A page's address, as the decoder says it: its channel's with its
/// number, its sub-code when it has sub-pages, and the run's query.
fn page_url(options: &Options, place: Place) -> String {
    let channel_url = &options.channel_url;
    let mut url =
        if place.subcode == 0 { format!("{channel_url}{:03X}", place.page) } else { format!("{channel_url}{:03X}/{:04X}", place.page, place.subcode) };
    if !options.query.is_empty() {
        url.push('?');
        url.push_str(&options.query);
    }
    url
}

/// A context's opening, from its manifest and the run, as the decoder
/// makes one (`decoder::scripts`).
#[expect(clippy::too_many_arguments, reason = "the opening's sources, each needed and none another's")]
fn opening(
    context: ContextId,
    manifest: &Manifest,
    options: &Options,
    subject: &Subject,
    place: Place,
    renderer: Renderer,
    level: Level,
    script: &Script<'_>,
) -> ContextOpen {
    let (script_name, source) = script;
    ContextOpen {
        context,
        api: manifest.api,
        renderer,
        level,
        page: place.page,
        subcode: place.subcode,
        flags: ContextFlags {
            pointer_press: manifest.pointer >= PointerClaim::Press,
            pointer_move: manifest.pointer >= PointerClaim::Move,
            wheel: manifest.wheel,
            text: manifest.text,
            network: manifest.network,
            from_disk: subject.from_disk,
            stream: manifest.stream,
        },
        tick_divisor: manifest.tick,
        language: manifest.language.clone().unwrap_or_else(|| DEFAULT_LANGUAGE.to_owned()),
        channel_url: options.channel_url.clone(),
        page_url: page_url(options, place),
        script_url: format!("{}{script_name}", options.channel_url),
        channel_title: subject.channel.as_ref().map(|channel| channel.title.clone()).unwrap_or_default(),
        seed: seed(&options.seed, context),
        epoch_seconds: FIXED_EPOCH_SECONDS,
        zone_minutes: 0,
        keys: manifest.keys.clone(),
        // The decoder names no sounds in an opening.
        sounds: Vec::new(),
        sound_files: manifest.sounds.clone(),
        source_bytes: u32::try_from(source.len()).unwrap_or(u32::MAX),
    }
}

/// The step of `tick` from the input script's items; gives what did not
/// fit and was dropped.
fn step_of(sequence: u32, page_tick: u64, items: &[&Item], first: Option<Event>) -> (Step, u64, bool) {
    let mut step = Step { sequence, tick: page_tick, flags: StepFlags { tick: true, ..StepFlags::default() }, ..Step::default() };
    let (mut dropped, mut closing) = (0_u64, false);
    step.events.extend(first);
    for item in items {
        // Each list is held to the bound its message has; more than a
        // step carries is dropped and counted, as a full queue's are.
        let fits = match item {
            Item::Event(event) | Item::Pointer { event, .. } | Item::Wheel { event, .. } => {
                (step.events.len() < MAX_STEP_EVENTS).then(|| step.events.push(event.clone()))
            }
            // The pause is a step of its own, after this one.
            Item::Hide => Some(()),
            Item::Show => {
                step.flags.resumed = true;
                Some(())
            }
            Item::Close => {
                closing = true;
                Some(())
            }
            Item::Painted(handle) => (step.painted.len() < MAX_WATCHED_PAINTINGS).then(|| step.painted.push(*handle)),
            Item::CycleEnded(handle) => (step.cycle_ended.len() < MAX_CYCLE_ENDS).then(|| step.cycle_ended.push(*handle)),
            Item::Sound(report) => (step.sound.len() < MAX_SOUND_REPORTS).then(|| step.sound.push(report.clone())),
            Item::Fault(fault) => (step.faults.len() < MAX_STEP_FAULTS).then(|| step.faults.push(fault.clone())),
        };
        if fits.is_none() {
            dropped = dropped.saturating_add(1);
        }
    }
    step.flags.closing = closing;
    (step, dropped, closing)
}

/// Everything a run holds while it steps.
struct Running {
    link: InProcess,
    screen: Screen,
    speaker: Speaker,
    wire: Wire,
    log: Log,
    budgets: Vec<(ContextId, Budget)>,
    stopped: Option<String>,
    /// What broke at a process boundary: the run ends with status 5.
    broken: Option<Broken>,
}

/// The voice operations the decoder's engine gave, as the decoder sends
/// each to the trusted core and the trusted core passes it to the sound
/// helper, given to the mixer; what of a script's the mixer refuses is the
/// scripts' to hear of, as the sound helper reports it and the trusted
/// core tells the decoder.
fn voiced(screen: &mut Screen, speaker: &mut Speaker, wire: &mut Wire, sounds: Vec<Audio>) -> Result<(), Broken> {
    for audio in sounds {
        let audio = FromDecoder::Audio(audio);
        wire.to_core(&audio)?;
        let FromDecoder::Audio(audio) = audio else { continue };
        let audio = ToSound::Audio { channel: VIEW, audio };
        wire.to_sound(&audio)?;
        let ToSound::Audio { audio, .. } = audio else { continue };
        if let Some((audio_channel, device, what)) = speaker.voice(audio) {
            wire.from_sound(&FromSound::LocalRefused { channel: VIEW, audio_channel, device, what })?;
            screen.refused(audio_channel, device, what, wire)?;
        }
    }
    Ok(())
}

/// What the trusted core tells the decoder as the page opens, before its
/// scripts: the page opened, its view, the pages shown, that its sound is
/// heard, the channel's facts and the page's query.
fn page_told(wire: &mut Wire, options: &Options, subject: &Subject, place: Place) -> Result<(), Broken> {
    let facts = ChannelFacts {
        channel_url: options.channel_url.clone(),
        channel_title: subject.channel.as_ref().map(|channel| channel.title.clone()).unwrap_or_default(),
        from_disk: subject.from_disk,
        epoch_seconds: FIXED_EPOCH_SECONDS,
        zone_minutes: 0,
    };
    for message in [
        ToDecoder::Opened(Some(place.page)),
        ToDecoder::SoundHeard(true),
        ToDecoder::View(View { page: place.page, subpage: Some(place.subcode), ..View::default() }),
        ToDecoder::Showing(vec![place.page]),
        ToDecoder::Script(ScriptOrder::Channel(facts)),
        ToDecoder::Script(ScriptOrder::PageQuery(options.query.clone())),
    ] {
        wire.to_decoder(&message)?;
    }
    Ok(())
}

/// A script as the trusted core gives it to the decoder: in pieces of at
/// most [`MAX_SOURCE_PIECE_BYTES`], with its name and the page it is for
/// (section 12.5).
fn source_told(wire: &mut Wire, level: ContextId, place: Place, (name, source): &Script<'_>) -> Result<(), Broken> {
    let total = u32::try_from(source.len()).map_err(|_| Broken(format!("{name}: a script longer than a source piece's length can say")))?;
    let mut offset = 0_u32;
    for piece in source.chunks(MAX_SOURCE_PIECE_BYTES) {
        let page = PageSub::new(place.page, place.subcode);
        wire.to_decoder(&ToDecoder::Script(ScriptOrder::Source(SourcePiece { level, page, name: name.clone(), total, offset, bytes: piece.to_vec() })))?;
        offset = offset.saturating_add(u32::try_from(piece.len()).unwrap_or(u32::MAX));
    }
    Ok(())
}

impl Running {
    /// An input script's item as the step carries it. A pointer line is
    /// completed as the browser's decoder completes the viewer's pointer
    /// (section 4.4, `Engine::script_hit`): a press, release or move
    /// whose line names no thing is given the things under it, topmost
    /// first, and its place within the thing hit (`localX`, `localY`),
    /// unless the line gives that place itself with `local=`.
    fn picked(&self, item: &Item) -> Option<Item> {
        if let Item::Wheel { event, thing_given, local_given } = item {
            return self.wheeled(event, *thing_given, *local_given);
        }
        let Item::Pointer { event, local_given } = item else { return Some(item.clone()) };
        let mut event = event.clone();
        let [first, x, y, thing] = event.numbers;
        let action = first & POINTER_ACTION_MASK;
        let placed = [PointerAction::DOWN, PointerAction::UP, PointerAction::MOVE].iter().any(|one| one.number() == action);
        let Some(hit) = self.screen.hit(x, y).filter(|_| placed) else { return Some(Item::Event(event)) };
        if thing == 0
            && event.payload.len() <= POINTER_FIXED_BYTES
            && let Some((topmost, others)) = hit.things.split_first()
        {
            event.numbers = [first, x, y, *topmost];
            event.payload.extend(others.iter().take(MAX_POINTER_OBJECTS).flat_map(|other| other.to_be_bytes()));
        }
        if !local_given && let Some(local) = event.payload.get_mut(POINTER_LOCAL_AT..POINTER_FIXED_BYTES) {
            for (to, from) in local.iter_mut().zip([hit.local.0, hit.local.1].into_iter().flat_map(i32::to_be_bytes)) {
                *to = from;
            }
        }
        Some(Item::Event(event))
    }

    /// A wheel line's event as the browser's decoder sends the viewer's
    /// wheel (sections 4.2 and 4.3, `Engine::script_wheel_hit`): to the
    /// thing under the pointer that the scripts made to take the wheel,
    /// detectable or not, with the place within it unless the line gives
    /// that with `local=`, and nowhere when no such thing is there. A
    /// line that names its thing is given as written.
    fn wheeled(&self, event: &Event, thing_given: bool, local_given: bool) -> Option<Item> {
        let mut event = event.clone();
        if thing_given {
            return Some(Item::Event(event));
        }
        let mut ints: Vec<i32> = event.payload.as_chunks::<{ size_of::<i32>() }>().0.iter().map(|bytes| i32::from_be_bytes(*bytes)).collect();
        let (Some(&x), Some(&y)) = (ints.get(WHEEL_X), ints.get(WHEEL_Y)) else { return Some(Item::Event(event)) };
        let hit = self.screen.wheel_hit(x, y)?;
        let [delta_x, delta_y, _, last] = event.numbers;
        event.numbers = [delta_x, delta_y, hit.things.first().copied().unwrap_or(0), last];
        if !local_given && let Some(local) = ints.get_mut(WHEEL_LOCAL) {
            local.copy_from_slice(&[hit.local.0, hit.local.1]);
            event.payload = ints.into_iter().flat_map(i32::to_be_bytes).collect();
        }
        Some(Item::Event(event))
    }

    /// Something broke at a process boundary: the run ends.
    fn broke(&mut self, tick: u64, broken: Broken) {
        self.log.runner(tick, &format!("broken: {broken}"));
        self.broken.get_or_insert(broken);
    }

    /// A step's work on the page ended the run, as `halt` says.
    fn halted(&mut self, tick: u64, halt: Halt) {
        match halt {
            Halt::Stopped(why) => {
                self.log.runner(tick, &format!("stopped: {why}"));
                self.stopped.get_or_insert(why);
            }
            Halt::Broken(broken) => self.broke(tick, broken),
        }
    }

    /// The voice operations the decoder's engine gave since the last
    /// call ([`voiced`]), then the scripts' watch list when it changed, as
    /// the decoder tells it after the batch's sound and the trusted core
    /// passes it to the sound helper (RULE-33 item 2).
    fn voices(&mut self, tick: u64) {
        let sounds = self.screen.take_sounds();
        let told = voiced(&mut self.screen, &mut self.speaker, &mut self.wire, sounds).and_then(|()| {
            let Some(open) = self.screen.watch_changed(&mut self.wire)? else { return Ok(()) };
            let watch = ToSound::Audio { channel: VIEW, audio: Audio::Watch(open.watch) };
            self.wire.to_sound(&watch)?;
            if let ToSound::Audio { audio: Audio::Watch(slots), .. } = watch {
                self.speaker.watch(slots);
            }
            Ok(())
        });
        if let Err(broken) = told {
            self.broke(tick, broken);
        }
    }

    /// What the mixer reported of the tick just rendered, as the sound
    /// helper tells it to the trusted core: its metered values, which the
    /// trusted core gives the decoder for the scripts' next step (section
    /// 3.5.8), and its refusals. Its error lines break the run: local
    /// sounds stopped for overrunning their time (RULE-62), and the
    /// instruments failed.
    fn sound_reports(&mut self, tick: u64) {
        let taken = (|| {
            for report in self.speaker.reports() {
                self.wire.from_sound(&report)?;
                match report {
                    FromSound::Metered { values, .. } => self.screen.metered(values, &mut self.wire)?,
                    FromSound::LocalRefused { audio_channel, device, what, .. } => self.screen.refused(audio_channel, device, what, &mut self.wire)?,
                    FromSound::LocalOverrun { count, .. } => {
                        return Err(Broken(format!("the sound helper: its local sounds overran their time and were stopped ({count} times; RULE-62)")));
                    }
                    // The trusted core's own, or a cue, which it gives a
                    // page's rule table and which the runner has none for.
                    FromSound::Sounding(_)
                    | FromSound::Spent { .. }
                    | FromSound::RenderShare { .. }
                    | FromSound::CueHeard { .. }
                    | FromSound::OutputThread { .. }
                    | FromSound::Unlinked { .. } => {}
                }
            }
            self.speaker.instruments_failed().map_or(Ok(()), |why| Err(Broken(format!("the sound helper: {why}"))))
        })();
        if let Err(broken) = taken {
            self.broke(tick, broken);
        }
    }

    /// The scripts stopped for good: the script host says FAILED for each
    /// context it held, and the decoder reports the stop to the trusted
    /// core.
    fn failed(&mut self, tick: u64, reason: FailReason, text: &str) {
        let held: Vec<ContextId> =
            [ContextId::Channel, ContextId::Page].into_iter().filter(|context| self.budgets.iter().any(|(open, _)| open == context)).collect();
        let told = self.wire.failed(&held, reason, text).and_then(|()| {
            let text = text.chars().filter(|character| !character.is_control()).take(protocol::script::MAX_LOG_CHARS).collect();
            self.wire.to_core(&FromDecoder::Script(ScriptReport::Stopped { reason, text }))
        });
        if let Err(broken) = told {
            self.broke(tick, broken);
        }
    }

    /// One step through the link, as the decoder asks it and the script
    /// host answers it; then its batch taken in.
    fn step(&mut self, tick: u64, step: &Step, files: &mut dyn ChannelFiles) -> Duration {
        let sequence = step.sequence;
        let step = match self.wire.step(step) {
            Ok(step) => step,
            Err(broken) => {
                self.broke(tick, broken);
                return Duration::ZERO;
            }
        };
        let stepped = Instant::now();
        let answered = self.link.step(step);
        let took = stepped.elapsed();
        match answered {
            Ok(batch) => match self.wire.batch(batch, Asked::Step(sequence)) {
                Ok(batch) => self.take(tick, &batch, true, files),
                Err(broken) => self.broke(tick, broken),
            },
            // The container stopped for good: the script host says so.
            Err(LinkError::Stopped(reason, text)) => {
                let error = LinkError::Stopped(reason, text.clone());
                self.stopped.get_or_insert_with(|| error.to_string());
                self.log.runner(tick, &format!("stopped: {error}"));
                self.failed(tick, reason, &text);
            }
            // The script host's library refused the step as its reader
            // would: in the browser the link breaks and the script host ends.
            Err(error) => self.broke(tick, Broken(format!("the decoder to the script host: the script host refused step {sequence}: {error}"))),
        }
        took
    }

    /// What was served of the scripts' sound files, in the log.
    fn served(&mut self, tick: u64) {
        let served = self.screen.take_served();
        for name in &served.loaded {
            self.log.runner(tick, &format!("sound file {name} loaded"));
        }
        for (name, from) in &served.streamed {
            self.log.runner(tick, &format!("stream {name} opened at byte {from}"));
        }
        for (name, why) in &served.failed {
            self.log.runner(tick, &format!("sound file {name} not given: {why:?}"));
        }
    }

    /// The scripts' sound at the tick: the receiver's clock, and the
    /// stream fed and answered.
    fn sound_tick(&mut self, tick: u64, files: &mut dyn ChannelFiles) {
        if let Err(halt) = self.screen.sound_tick(files, &mut self.wire) {
            self.halted(tick, halt);
        }
        self.voices(tick);
        self.served(tick);
    }

    /// Takes a batch in: the page, the mixer, the log.
    fn take(&mut self, tick: u64, batch: &Batch, draws: bool, files: &mut dyn ChannelFiles) {
        // The decoder's side of the step: a batch it refuses, or a rate
        // passed, fails the scripts as it does in the browser.
        if let Err(halt) = self.screen.apply(tick, batch, draws, files, &mut self.wire) {
            self.halted(tick, halt);
        }
        self.voices(tick);
        self.served(tick);
        if let Some(verdicts) = &batch.verdicts {
            // One letter an event: C its default was cancelled, h a
            // listener heard it, - neither.
            let letters: String = verdicts
                .iter()
                .map(|verdict| {
                    if verdict.cancelled {
                        'C'
                    } else if verdict.handled {
                        'h'
                    } else {
                        '-'
                    }
                })
                .collect();
            self.log.runner(tick, &format!("verdicts {letters}"));
        }
        for line in batch.log.iter().flatten() {
            let level = LEVEL_NAMES.get(usize::from(line.level)).copied().unwrap_or("log");
            self.log.line(tick, context_name(line.context), level, &line.text);
        }
        if let Some(title) = &batch.title {
            self.log.runner(tick, &format!("title {title}"));
        }
        if let Some(target) = &batch.navigate {
            // The runner shows one page: where a script asked to go is
            // logged, and the page stays.
            self.log.runner(tick, &format!("navigate {target}"));
        }
        for state in batch.state.iter().flatten() {
            if let Some(reason) = state.stopped
                && self.stopped.is_none()
            {
                let why = format!("the {} context was stopped: {reason:?}", context_name(state.context));
                self.stopped = Some(why.clone());
                // A container stopped during a step answered it; the
                // script host then says FAILED (`script-host`).
                if draws {
                    self.failed(tick, reason, &why);
                }
            }
        }
        for (context, budget) in &mut self.budgets {
            if let Some(container) = self.link.container()
                && container.is_open(*context)
            {
                budget.observe(&container.budget(*context));
            }
        }
    }
}

/// Opens one context, its script given to the decoder by the trusted
/// core and the opening sent through the link; a refusal is status 3, a
/// stop status 2, a refusal at a boundary status 5.
fn open(running: &mut Running, open: &ContextOpen, script: &Script<'_>, place: Place) -> Result<(), Failure> {
    let context = open.context;
    source_told(&mut running.wire, context, place, script)?;
    let (open, source) = running.wire.open(open, script.1)?;
    running.link.open(open, &source).map_err(|error| match error {
        LinkError::Stopped(..) => Failure { status: Status::Stopped, message: format!("the {} script: {error}", context_name(context)) },
        LinkError::Refused(_) | LinkError::Context(_) => Failure::refused(format!("the {} script: {error}", context_name(context))),
    })?;
    running.budgets.push((context, Budget::default()));
    Ok(())
}

/// Runs what `options` asks for on the files `blobs` hold.
///
/// # Errors
/// A run that could not begin: status 4 for a file the engine or a
/// reader refuses, status 3 for a script or manifest refused, status 2
/// for a script stopped at its top level. A run that began always gives
/// its outcome, whose report says how it ended.
#[expect(clippy::too_many_lines, reason = "the run from its opening to its files, in the order things happen")]
pub fn run(options: &Options, blobs: &[Blob], mut network: Box<dyn Network>, outside: &mut dyn Outside) -> Result<Outcome, Failure> {
    let began = Instant::now();
    let subject = subject(options, blobs)?;
    let rendering = options.command == Command::Render;
    // An input script is given to the scripts as it is written; the keys
    // of `--keys` are given as the browser gives a viewer's keys, by what
    // the manifests claim, once they are read.
    let written_input = find(blobs, INPUT).map(crate::input::parse).transpose().map_err(Failure::usage)?;
    // The page file, in the decoder's engine, read by its readers.
    let mut wire = Wire::new();
    let mut screen = Screen::new(subject.place, &options.channel_url);
    if let Some((bytes, packets)) = &subject.page_file {
        screen.page_file(bytes, *packets, &mut wire)?;
    }
    screen.settle_subpage();
    let place = screen.place();
    page_told(&mut wire, options, &subject, place)?;
    let in_page_file =
        screen.script_names().into_iter().rev().find(|(page, subcode, _)| (*page, *subcode) == (place.page, place.subcode)).and_then(|(_, _, name)| name);
    if subject.channel.as_ref().is_some_and(|channel| channel.scripts_ignored) {
        return Err(Failure::usage(
            "nothing to run: the channel is live (its channel.ttx has the member `push`), and a live channel runs no script (section 12.1)",
        ));
    }
    // A script the readers name that was not given is read from the
    // channel's files now: a channel on the web's are read only when a run
    // knows which it needs.
    let fetched = missing_scripts(&subject, place, in_page_file.as_deref(), blobs, outside);
    let given: Vec<Blob> = blobs.iter().cloned().chain(fetched).collect();
    let blobs = given.as_slice();
    let (page_script, channel_script) = scripts(&subject, place, in_page_file.as_deref(), blobs)?;
    // A page with no script is shown and heard as the decoder shows and
    // plays it, its own sound records and all; with no page file either,
    // there is nothing.
    if page_script.is_none() && channel_script.is_none() && subject.page_file.is_none() {
        return Err(Failure::usage(format!(
            "nothing to run: page {:03X} has no page file and no script. Give a page file (.tti, .t42) or a script (.js), or name the page's in the channel file's `scripts`",
            place.page
        )));
    }
    let scripted = page_script.is_some() || channel_script.is_some();
    // A manifest is read by the decoder's own reader, before any code runs.
    let read_manifest = |script: Option<&Script<'_>>, which: &str| {
        let read = |(name, source): &Script<'_>| {
            let manifest = manifest::read(source).map_err(|why| Failure::refused(format!("the {which} script {name} was not run: {why}")))?;
            if manifest.api > neoteletext_script::API_VERSION {
                return Err(Failure::refused(format!(
                    "the {which} script {name} was not run: its manifest names a later version of the API than this runner has"
                )));
            }
            Ok(manifest)
        };
        script.map(read).transpose()
    };
    let page_manifest = read_manifest(page_script.as_ref(), "page")?;
    let channel_manifest = read_manifest(channel_script.as_ref(), "channel")?;
    let input = match written_input {
        Some(input) => input,
        None if !options.keys.is_empty() => {
            let manifests: Vec<&Manifest> = channel_manifest.iter().chain(page_manifest.iter()).collect();
            InputScript::of_keys(&options.keys, &manifests).map_err(Failure::usage)?
        }
        None => InputScript::default(),
    };
    // Section 3.1, as the decoder decides it: for a script attached to a
    // page file the manifest's renderer equals the page file's or is
    // absent; a JavaScript page draws on the renderer its manifest names.
    let held = screen.held_renderer();
    let named = page_manifest.as_ref().and_then(|manifest| manifest.renderer);
    if let (Some(named), Some(held)) = (named, held)
        && named != held
    {
        return Err(Failure::refused(format!(
            "the page script: its manifest names another renderer ({}) than its page file's ({})",
            renderer_name(named),
            renderer_name(held)
        )));
    }
    let renderer = held.or(named).unwrap_or(Renderer::Teletext);
    let level = screen.level();
    for (context, manifest) in [(ContextId::Channel, &channel_manifest), (ContextId::Page, &page_manifest)] {
        if let Some(manifest) = manifest {
            screen.declare(context, Declared { sounds: manifest.sounds.clone(), stream: manifest.stream });
        }
    }
    let mut speaker = Speaker::new(rendering);
    // The page's own sounds: none is a script's to be told of.
    let sounds = screen.take_sounds();
    voiced(&mut screen, &mut speaker, &mut wire, sounds)?;

    // The scripts, through the one link.
    let engine = Engine::new().map_err(|stop| Failure { status: Status::Stopped, message: format!("the script engine could not start: {stop}") })?;
    let settings = if options.strict_time {
        // Behind every entry, as in the browser's script host (section
        // 3.2 rule 5b): a callback that does not return ends this process
        // with the status of a stopped script.
        let watchdog = Watchdog::start(|| std::process::exit(i32::from(Status::Stopped.code())))
            .map_err(|error| Failure::usage(format!("the watchdog thread could not start: {error}")))?;
        Settings { time: TimeLimits::default(), watchdog: Some(watchdog) }
    } else {
        Settings { time: TimeLimits::unhurried(), watchdog: None }
    };
    let mut running =
        Running { link: InProcess::new(engine, settings), screen, speaker, wire, log: Log::default(), budgets: Vec::new(), stopped: None, broken: None };
    // The channel context first, then the page's (section 3.1); the
    // channel context is told the renderer of the page as the decoder
    // then holds it.
    if let (Some(script), Some(manifest)) = (&channel_script, &channel_manifest) {
        let told = held.unwrap_or(Renderer::Teletext);
        open(&mut running, &opening(ContextId::Channel, manifest, options, &subject, place, told, level, script), script, place)?;
    }
    if let (Some(script), Some(manifest)) = (&page_script, &page_manifest) {
        open(&mut running, &opening(ContextId::Page, manifest, options, &subject, place, renderer, level, script), script, place)?;
    }
    let language = page_manifest.as_ref().and_then(|manifest| manifest.language.clone()).unwrap_or_else(|| DEFAULT_LANGUAGE.to_owned());
    running.screen.open(renderer, &language);
    let channel_source = channel_script.as_ref();
    let start_micros = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);

    // The channel context is told the page is shown, in its first step.
    let mut first_event = channel_source.map(|_| Event {
        kind: EventKind::PageShow,
        numbers: [i32::from(place.page), i32::from(place.subcode), i32::from(renderer.code()), 0],
        payload: page_url(options, place).into_bytes(),
    });
    let snapshot_ticks = options.snapshot_ticks();
    let mut files: Vec<Blob> = Vec::new();
    let (mut times, mut events, mut dropped) = (Vec::new(), 0_u64, 0_u64);
    let (mut hidden, mut page_tick, mut sequence, mut ticks_run) = (false, 0_u64, 0_u32, 0_u64);
    // The keys the scripts were given as down and not yet as up.
    let mut held_keys: Vec<String> = Vec::new();
    let paced = Instant::now();
    // For --until-silent: whether the page has been heard, and since when
    // it has been quiet.
    let (mut heard, mut quiet_since, mut frames) = (false, 0_u64, 0_u64);
    let last_input = input.last_tick();
    for tick in 0..options.ticks {
        if (options.pace || network.real_time())
            && let Some(due) = paced.checked_add(Duration::from_micros(crate::limits::tick_due_us(tick)))
        {
            // Waiting for the tick's own moment, and no longer.
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
        }
        ticks_run = tick.saturating_add(1);
        running.screen.set_tick(tick);
        let picked: Vec<Item> = input.at(tick).filter_map(|item| running.picked(item)).collect();
        let items: Vec<&Item> = picked.iter().collect();
        let shown_again = items.iter().any(|item| matches!(item, Item::Show));
        let mut closing = false;
        running.sound_tick(tick, outside);
        // A hidden tab's scripts are paused: no step, no tick, no timer,
        // and the page's tick count stands still (section 3.2). A page
        // with no script has none to step.
        if !scripted {
            dropped = dropped.saturating_add(u64::try_from(items.len()).unwrap_or(u64::MAX));
            closing = items.iter().any(|item| matches!(item, Item::Close));
        } else if !hidden || shown_again {
            // Each answer as the web client writes it and the script host
            // reads it, and the decoder told it came (DEC-7939).
            for answer in network.answers(tick) {
                let told = running.wire.answer(&answer).and_then(|()| running.wire.to_decoder(&ToDecoder::Script(ScriptOrder::NetworkAnswered)));
                match told {
                    Ok(()) => running.link.network(answer),
                    Err(broken) => running.broke(tick, broken),
                }
            }
            let (mut step, lost, closes) = step_of(sequence, page_tick, &items, first_event.take());
            let room = MAX_SOUND_REPORTS.saturating_sub(step.sound.len());
            let (audio_values, refused) = running.screen.step_sound(room);
            step.audio_values = audio_values;
            step.sound.extend(refused);
            // The decoder's report of the watched drawings that became
            // whole, beside any the input script gives.
            for handle in running.screen.painted() {
                if step.painted.len() < MAX_WATCHED_PAINTINGS && !step.painted.contains(&handle) {
                    step.painted.push(handle);
                }
            }
            closing = closes;
            dropped = dropped.saturating_add(lost);
            events = events.saturating_add(u64::try_from(step.events.len()).unwrap_or(u64::MAX));
            let hides = items.iter().any(|item| matches!(item, Item::Hide));
            for event in &step.events {
                let name = String::from_utf8_lossy(&event.payload).into_owned();
                match event.kind {
                    EventKind::KeyDown if !held_keys.contains(&name) => held_keys.push(name),
                    EventKind::KeyUp => held_keys.retain(|held| *held != name),
                    _ => {}
                }
            }
            times.push(running.step(tick, &step, outside));
            sequence = sequence.wrapping_add(1);
            page_tick = page_tick.saturating_add(1);
            // The tab is hidden: as the decoder does it, one more step
            // that is no tick, the last before the pause, carrying the
            // release of every key held, marked as not seen (section 4.7).
            if hides && running.stopped.is_none() && running.broken.is_none() {
                let releases: Vec<Event> = held_keys.drain(..).take(MAX_STEP_EVENTS).map(|name| decoder::scripts::events::lost_release(&name)).collect();
                events = events.saturating_add(u64::try_from(releases.len()).unwrap_or(u64::MAX));
                let pause = Step {
                    sequence,
                    tick: page_tick.saturating_sub(1),
                    flags: StepFlags { pausing: true, ..StepFlags::default() },
                    events: releases,
                    ..Step::default()
                };
                sequence = sequence.wrapping_add(1);
                running.step(tick, &pause, outside);
                hidden = true;
            } else if shown_again {
                hidden = false;
            }
            for message in running.link.take_requests() {
                match running.wire.request(&message) {
                    Ok(()) => network.request(tick, message),
                    Err(broken) => running.broke(tick, broken),
                }
            }
            network.serve(outside);
        } else {
            dropped = dropped.saturating_add(u64::try_from(items.len()).unwrap_or(u64::MAX));
        }
        if let Err(broken) = running.screen.paint(&mut running.wire) {
            running.broke(tick, broken);
        }
        let (block, peak) = running.speaker.tick();
        if rendering && let Err(why) = outside.sound(block) {
            return Err(Failure::usage(format!("the sound could not be kept: {why}")));
        }
        // What the mixer reported of the tick just rendered: the scripts'
        // watched values at the next step (section 3.5.8).
        running.sound_reports(tick);
        if snapshot_ticks.binary_search(&tick).is_ok() {
            match running.screen.snapshot(&mut running.wire) {
                Ok(Ok(png)) => files.push((snapshot_name(tick), png)),
                Ok(Err(why)) => running.log.runner(tick, &format!("no snapshot: {why}")),
                Err(broken) => running.broke(tick, broken),
            }
        }
        if options.is_frame_tick(tick) {
            match running.screen.snapshot(&mut running.wire) {
                Ok(Ok(png)) => outside.frame(frames, &png).map_err(|why| Failure::usage(format!("a picture could not be kept: {why}")))?,
                Ok(Err(why)) => running.log.runner(tick, &format!("no picture: {why}")),
                Err(broken) => running.broke(tick, broken),
            }
            frames = frames.saturating_add(1);
        }
        if peak > SILENCE_PEAK || running.screen.stream_busy() {
            heard |= peak > SILENCE_PEAK;
            quiet_since = tick;
        }
        let stops = match options.stop {
            Stop::Length => false,
            Stop::Silent => heard && tick.saturating_sub(quiet_since) >= SILENCE_HOLD_TICKS,
            Stop::InputEnd => last_input.is_none_or(|last| tick >= last),
        };
        if stops {
            running.log.runner(tick, if options.stop == Stop::Silent { "stopped: the page fell silent" } else { "stopped: the input has all been given" });
        }
        if closing || running.stopped.is_some() || running.broken.is_some() || stops {
            break;
        }
    }
    // The contexts end: the page's, then the channel's, each with its
    // one handling of `close`; what that staged is the last batch.
    let memory = running.link.container().map_or((0, 0), |container| container.memory());
    for context in [ContextId::Page, ContextId::Channel] {
        // Through the link while it stands: a close it asks is answered
        // by exactly one batch (section 11.2).
        let asked = match running.wire.close(context) {
            Ok(asked) => asked,
            Err(broken) => {
                running.broke(ticks_run, broken);
                false
            }
        };
        running.link.close(context);
        let staged = match running.link.container() {
            Some(container) => Some(container.drain(sequence)),
            None => running.link.take_closing(sequence),
        };
        let staged = if asked {
            match running.wire.batch(staged.unwrap_or_else(|| Batch::new(sequence)), Asked::Close(context)) {
                Ok(batch) => Some(batch),
                Err(broken) => {
                    running.broke(ticks_run, broken);
                    None
                }
            }
        } else {
            staged
        };
        if let Some(batch) = staged {
            // A close's batch draws nothing; its sound stops are carried out.
            running.take(ticks_run, &batch, false, outside);
        }
    }

    let status = if running.broken.is_some() {
        Status::Broken
    } else if running.stopped.is_some() {
        Status::Stopped
    } else {
        Status::Matched
    };
    let budgets: Vec<(&'static str, Budget)> = running.budgets.iter().map(|(context, budget)| (context_name(*context), budget.clone())).collect();
    files.push((LOG_FILE.to_owned(), core::mem::take(&mut running.log.text).into_bytes()));
    files.push((BUDGET_FILE.to_owned(), budget_file(&budgets)));
    if !rendering {
        files.push((SOUND_FILE.to_owned(), running.speaker.wav()));
    }
    if let Some(recording) = network.recording() {
        files.push((RECORDING.to_owned(), recording));
    }
    let report = Report {
        status,
        message: running.broken.as_ref().map(|broken| broken.0.clone()).or_else(|| running.stopped.clone()).unwrap_or_default(),
        seed: options.seed.clone(),
        ticks: ticks_run,
        renderer: renderer_name(renderer),
        times: Times::of(&mut times),
        start_micros,
        output_bytes: running.screen.output_bytes,
        network: network.counts(),
        deterministic: network.deterministic(),
        events,
        events_dropped: dropped,
        log_lines: running.log.lines,
        log_dropped: running.log.dropped,
        sound_operations: running.speaker.operations,
        sound_peak: running.speaker.peak,
        memory,
        budgets,
        files: files.iter().filter(|(name, _)| is_kept(name)).map(|(name, bytes)| (name.clone(), sha256(bytes))).collect(),
    };
    files.push((REPORT_JSON.to_owned(), report.json().into_bytes()));
    files.push((REPORT_TEXT.to_owned(), report.text().into_bytes()));
    Ok(Outcome { report, files })
}
