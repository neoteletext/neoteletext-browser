//! The sound helper's loop: the trusted core's messages read on a thread
//! of their own and applied to the mixers, and the channels sounding told
//! back, the device running only while one does.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, BufReader, BufWriter};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use crate::audio::{self, Speaker};
use protocol::sound::{FromSound, ToSound, read_to_sound, write_from_sound};

/// How often the loudest sample is reported while tracing.
const TRACE_EVERY: Duration = Duration::from_millis(500);

/// What wakes the helper's loop.
enum Wake {
    /// A message from the trusted core, or the end of its pipe.
    Core(Option<ToSound>),
    /// The pipe broke, or a message was malformed.
    Broken(String),
    /// The channels sounding changed, or whether the device is wanted.
    Sounding(BTreeSet<u32>),
    /// The audio thread has reports waiting, a step of the render budget,
    /// or the device's trouble (page-rules.md RULE-33, RULE-62, RULE-97,
    /// RULE-109; TODO-7757 step 5).
    Told(audio::Told),
    /// The device opened again with a buffer of `size` (RULE-97), off the
    /// loop (TODO-8275): the stream to put in place, or why it did not.
    Opened { size: audio::buffer::Size, stream: Result<sound_output::Output, String> },
}

/// The most instrument processes this helper holds links to: one for each
/// channel identity whose views play local sounds (DEC-7773 item 2), and
/// every identity has a view, each in a tab of its own.
const MAX_LINKS: usize = protocol::MAX_TABS;

/// The instrument processes' links (DEC-7605, DEC-7773 item 2): the broker
/// hands this helper each one's pipes on its own channel, and the trusted
/// core names the one each view's local sounds are rendered by. Without the
/// channel every other sound plays, and a local sound is refused.
struct Links {
    channel: Option<confine::broker::InstrumentsLinks>,
    held: BTreeMap<u32, Arc<audio::Link>>,
    /// Each link's silent blocks are traced (TODO-8086).
    trace: bool,
}

impl Links {
    fn inherited(trace: bool) -> Self {
        let channel = confine::broker::InstrumentsLinks::inherited()
            .inspect_err(|error| eprintln!("neoteletext-sound: no instrument processes, so no local sounds: {error}"))
            .ok();
        Self { channel, held: BTreeMap::new(), trace }
    }

    /// The link the broker handed as `link`, taken from the channel the
    /// first time a view is routed to it.
    fn get(&mut self, link: u32) -> Result<Arc<audio::Link>, String> {
        if let Some(held) = self.held.get(&link) {
            return Ok(Arc::clone(held));
        }
        if self.held.len() >= MAX_LINKS {
            return Err(String::from("as many instrument processes as there may be tabs are held"));
        }
        let channel = self.channel.as_mut().ok_or("no channel to the broker")?;
        let taken = channel.take(link).map_err(|error| error.to_string())?;
        eprintln!("neoteletext-sound: the instrument process is confined (number {link}): {}", taken.report);
        let held = audio::Link::new(taken.requests, taken.replies, audio::Deadlines::SHIPPED);
        self.held.insert(link, Arc::clone(&held));
        if self.trace {
            trace_silences(link, Arc::downgrade(&held));
        }
        Ok(held)
    }

    /// The instrument process `link` was ended: its pipes go once its last
    /// local sound has.
    fn forget(&mut self, link: u32) -> Option<Arc<audio::Link>> {
        if let Some(channel) = self.channel.as_mut() {
            channel.forget(link);
        }
        self.held.remove(&link)
    }
}

/// Says on standard error the blocks of instrument process `number` played
/// as silence, each time they change, until its link is gone (TODO-8086: a
/// late block is silence and counted, never a stop).
fn trace_silences(number: u32, link: std::sync::Weak<audio::Link>) {
    std::thread::spawn(move || {
        let mut said = audio::Silences::default();
        while let Some(link) = link.upgrade() {
            let silences = link.silences();
            drop(link);
            if silences != said {
                eprintln!(
                    "neoteletext-sound: instrument process {number}: {} blocks late and silent, {} not asked while it owed two",
                    silences.late, silences.held_back
                );
                said = silences;
            }
            std::thread::sleep(TRACE_EVERY);
        }
    });
}

/// Plays the voice operations the trusted core sends on standard input
/// through the default output device, and tells it on standard output
/// which channels sound, until it closes the pipe or says to stop.
///
/// # Errors
/// No output device, a malformed message, or a pipe that fails.
pub fn run() -> Result<(), String> {
    let trace = std::env::var_os("NEOTELETEXT_AUDIO_TRACE").is_some();
    let mut links = Links::inherited(trace);
    let mut speaker = Speaker::open().map_err(|reason| format!("no sound: {reason}"))?;
    let (wakes, woken) = mpsc::channel();
    // The trusted core's messages, read on a thread of their own.
    let from_core = wakes.clone();
    std::thread::spawn(move || {
        let mut input = BufReader::new(io::stdin().lock());
        loop {
            let wake = match read_to_sound(&mut input) {
                Ok(Some(message)) => {
                    // RULE-66's hops: when the helper read a LocalMidi.
                    #[cfg(feature = "timed-test")]
                    if let ToSound::Audio { audio: protocol::audio::Audio::LocalMidi { status, data1, .. }, .. } = &message {
                        protocol::timed_test::mark("sound", "local-midi-read", Instant::now(), format_args!("{status:02X} {data1}"));
                    }
                    Wake::Core(Some(message))
                }
                Ok(None) => Wake::Core(None),
                Err(error) => Wake::Broken(error.to_string()),
            };
            let last = !matches!(wake, Wake::Core(Some(_)));
            if from_core.send(wake).is_err() || last {
                return;
            }
        }
    });
    // Which channels sound, from the mixer's own wakes (decision 46).
    if let Some(sounding_wakes) = speaker.wakes.take() {
        let mixers = Arc::clone(&speaker.mixers);
        let to_loop = wakes.clone();
        std::thread::spawn(move || audio::watch(&mixers, &sounding_wakes, |sounding| to_loop.send(Wake::Sounding(sounding)).is_ok()));
    }
    // The audio thread's word that reports wait, for the trusted core.
    if let Some(told) = speaker.told.take() {
        let to_loop = wakes.clone();
        std::thread::spawn(move || {
            for told in told {
                if to_loop.send(Wake::Told(told)).is_err() {
                    return;
                }
            }
        });
    }
    if trace {
        let peak = Arc::clone(&speaker.peak);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(TRACE_EVERY);
                let loudest = peak.swap(0, std::sync::atomic::Ordering::Relaxed);
                if loudest > 0 {
                    eprintln!("neoteletext-sound: audio peak {loudest}");
                }
            }
        });
    }
    // Kept for the device's openings again (RULE-97), each on a thread of
    // its own; the loop ends on the trusted core's end, not on this.
    let opened = wakes;
    let mut reopen = Reopen::default();
    // The channels sounding, held while the device starts (`take`).
    let mut held = None;
    let mut output = BufWriter::new(io::stdout().lock());
    tell_output_thread(&speaker, &mut output)?;
    // The device's buffer (page-rules.md RULE-97): what it grants, and the
    // policy of when it is small.
    let (offered, rate_hz) = speaker.offered();
    let small = audio::buffer::small(offered, rate_hz);
    // The timed test's setting "the device buffer left at 480 frames", for
    // its figures before RULE-97 (RULE-66).
    #[cfg(feature = "timed-test")]
    let small = small.filter(|_| !protocol::timed_test::setting(protocol::timed_test::USUAL_DEVICE_BUFFER));
    let mut policy = audio::buffer::Policy::new(small.is_some());
    let mut open_locals = 0_usize;
    loop {
        // The one deadline the loop has is the linger's end, a ceiling on
        // the wait; with none it waits on its messages alone.
        let wake = match policy.due() {
            Some(due) => match woken.recv_timeout(due.saturating_duration_since(Instant::now())) {
                Ok(wake) => Some(wake),
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            },
            None => match woken.recv() {
                Ok(wake) => Some(wake),
                Err(_) => return Ok(()),
            },
        };
        let change = match &wake {
            None => policy.wake(Instant::now()),
            Some(Wake::Told(audio::Told::DeviceTrouble)) => {
                speaker.trouble_taken();
                policy.trouble()
            }
            Some(_) => audio::buffer::Change::None,
        };
        resize(&mut speaker, &mut output, &mut reopen, &opened, change, small)?;
        let Some(wake) = wake else { continue };
        if let Wake::Opened { size, stream } = wake {
            reopen.opened(&mut speaker, &mut output, &opened, size, stream, trace)?;
            continue;
        }
        if take(&mut speaker, &mut links, &mut output, &mut held, wake, trace)? {
            return Ok(());
        }
        let now_open = speaker.mixers.lock().unwrap_or_else(std::sync::PoisonError::into_inner).locals_open();
        if now_open != open_locals {
            open_locals = now_open;
            let change = policy.locals(now_open, Instant::now());
            resize(&mut speaker, &mut output, &mut reopen, &opened, change, small)?;
        }
    }
}

/// The device's opening again with another buffer (RULE-97), done off the
/// loop: on a busy machine the sound server took seconds to make the new
/// stream, and a loop that waited for it applied none of the views'
/// operations meanwhile, so a page's first notes came past their time and
/// were dropped, never played late (TODO-8275). The stream playing goes on
/// meanwhile, at the buffer it has.
#[derive(Default)]
struct Reopen {
    /// The size an opening under way asked for.
    opening: Option<audio::buffer::Size>,
    /// The size asked for since, to open once that one is done.
    next: Option<audio::buffer::Size>,
}

impl Reopen {
    /// Opens the device at `size` unless it is that size or opening at it;
    /// while another opening is under way, after it.
    fn ask(&mut self, speaker: &Speaker, opened: &mpsc::Sender<Wake>, size: audio::buffer::Size) {
        match self.opening {
            Some(opening) => self.next = (size != opening).then_some(size),
            None if size == speaker.size() => {}
            None => {
                self.opening = Some(size);
                let open = speaker.opener(size);
                let to_loop = opened.clone();
                std::thread::spawn(move || drop(to_loop.send(Wake::Opened { size, stream: open() })));
            }
        }
    }

    /// The opening at `size` is done: its stream put in place, and the next
    /// size asked meanwhile opened.
    fn opened(
        &mut self,
        speaker: &mut Speaker,
        output: &mut impl io::Write,
        opened: &mpsc::Sender<Wake>,
        size: audio::buffer::Size,
        stream: Result<sound_output::Output, String>,
        trace: bool,
    ) -> Result<(), String> {
        self.opening = None;
        let thread_before = speaker.output_thread();
        if let Err(error) = stream.and_then(|stream| speaker.install(stream, size)) {
            eprintln!("neoteletext-sound: the audio output's buffer: {error}");
        } else {
            // When the device's buffer changed (RULE-97; TODO-8275).
            #[cfg(feature = "timed-test")]
            protocol::timed_test::mark("sound", "device-resized", Instant::now(), format_args!("{size:?}"));
            if trace {
                eprintln!("neoteletext-sound: the output device's buffer is {:?}", speaker.size());
            }
            // A stream opened again has a thread of its own; one left as it
            // was keeps its thread, already named.
            if speaker.output_thread() != thread_before {
                tell_output_thread(speaker, output)?;
            }
        }
        if let Some(next) = self.next.take() {
            self.ask(speaker, opened, next);
        }
        Ok(())
    }
}

/// Asks for the device at the size `change` asks for (RULE-97), opened off
/// the loop ([`Reopen`]), and on a fallback reports fault 7 with count 0
/// once to each view with a local sound open, whose sounds go on playing.
fn resize(
    speaker: &mut Speaker,
    output: &mut impl io::Write,
    reopen: &mut Reopen,
    opened: &mpsc::Sender<Wake>,
    change: audio::buffer::Change,
    small: Option<u32>,
) -> Result<(), String> {
    use audio::buffer::{Change, Size};
    let (offered, rate_hz) = speaker.offered();
    let size = match (change, small) {
        (Change::None, _) | (Change::Small, None) => return Ok(()),
        (Change::Small, Some(frames)) => Size::Frames(frames),
        (Change::Usual | Change::FallBack, _) => audio::buffer::usual(offered, rate_hz),
    };
    reopen.ask(speaker, opened, size);
    if change == Change::FallBack {
        let views = speaker.mixers.lock().unwrap_or_else(std::sync::PoisonError::into_inner).views_with_locals();
        for channel in views {
            tell(output, &FromSound::LocalOverrun { channel, count: 0 })?;
        }
    }
    Ok(())
}

/// Takes one wake of the loop; whether the helper is to end. `held` is the
/// channels sounding while the device starts, told once it plays
/// (`Told::Playing`): starting a stopped device can wait seconds for the
/// sound server, and a view told sooner would think its first notes heard
/// (TODO-8275).
fn take(
    speaker: &mut Speaker,
    links: &mut Links,
    output: &mut impl io::Write,
    held: &mut Option<BTreeSet<u32>>,
    wake: Wake,
    trace: bool,
) -> Result<bool, String> {
    match wake {
        // A view of a channel identity whose instrument process the broker
        // started (DEC-7773 item 2): its local sounds go there alone.
        Wake::Core(Some(ToSound::Instruments { channel, link })) => match links.get(link) {
            Ok(link) => speaker.mixers.lock().unwrap_or_else(std::sync::PoisonError::into_inner).attach(channel, link),
            Err(reason) => eprintln!("neoteletext-sound: channel {channel}: no instrument process, so no local sounds: {reason}"),
        },
        Wake::Core(Some(ToSound::Unlink { link })) => {
            if let Some(held) = links.forget(link) {
                speaker.mixers.lock().unwrap_or_else(std::sync::PoisonError::into_inner).detach(&held);
                held.let_go();
            }
            tell(output, &FromSound::Unlinked { link })?;
        }
        Wake::Core(Some(ToSound::Audio { channel, audio: operation })) => {
            if trace && !matches!(operation, protocol::audio::Audio::Samples { .. } | protocol::audio::Audio::StreamSamples { .. }) {
                eprintln!("neoteletext-sound: channel {channel}: {operation:?}");
            }
            if let Some((audio_channel, device, what)) = audio::apply(&speaker.mixers, channel, operation) {
                tell(output, &FromSound::LocalRefused { channel, audio_channel, device, what })?;
            }
        }
        Wake::Core(Some(ToSound::Settings { sound, volume })) => audio::set_sound(&speaker.mixers, sound, volume),
        Wake::Core(Some(ToSound::TotalHeld { samples })) => audio::set_total_held(&speaker.mixers, samples),
        Wake::Core(Some(ToSound::Close) | None) => return Ok(true),
        Wake::Broken(reason) => return Err(format!("bad message from the trusted core: {reason}")),
        Wake::Sounding(sounding) => {
            // The device runs only while a channel sounds (decision 53)
            // or a local sound plays, heard or not (RULE-62); the trace
            // says when it starts and stops (TODO-1243).
            let mut mixers = speaker.mixers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let playing = mixers.device_wanted();
            if !playing {
                // One report of zeros, then none while it is stopped
                // (RULE-33 item 3).
                mixers.report_silence();
            }
            drop(mixers);
            let changed = speaker.set_playing(playing);
            if changed && trace {
                eprintln!("neoteletext-sound: the output device {}", if playing { "started" } else { "stopped" });
            }
            #[cfg(feature = "timed-test")]
            if changed && playing {
                protocol::timed_test::mark("sound", "device-started", Instant::now(), format_args!(""));
            }
            if playing && (changed || held.is_some()) {
                *held = Some(sounding);
            } else {
                *held = None;
                tell(output, &FromSound::Sounding(sounding.into_iter().collect()))?;
            }
        }
        // The device started plays: what sounds is told now.
        Wake::Told(audio::Told::Playing) => {
            if let Some(sounding) = held.take() {
                tell(output, &FromSound::Sounding(sounding.into_iter().collect()))?;
            }
        }
        // Every report waiting, taken under the lock and told after it
        // (TODO-7757 step 5).
        Wake::Told(audio::Told::Waiting) => {
            let reports = speaker.mixers.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take_reports();
            for report in &reports {
                match report {
                    FromSound::LocalOverrun { channel, .. } => {
                        eprintln!("neoteletext-sound: channel {channel}: its local sounds overran their time and were stopped");
                    }
                    FromSound::LocalRefused { channel, audio_channel, device, what } if trace => {
                        eprintln!("neoteletext-sound: channel {channel}: audio channel {audio_channel} device {device}: the render budget's step {what:?}");
                    }
                    _ => {}
                }
                tell(output, report)?;
            }
        }
        // The render budget's step (DEC-7888 item 4): event 25's
        // `degraded`.
        Wake::Told(audio::Told::Degraded { channel, voice, device, what }) => {
            if trace {
                eprintln!("neoteletext-sound: channel {channel}: audio channel {voice} device {device}: the render budget's step {what:?}");
            }
            tell(output, &FromSound::LocalRefused { channel, audio_channel: voice, device, what })?;
        }
        // Taken by the loop's buffer policy (RULE-97), and by its opening
        // again (`Reopen::opened`).
        Wake::Told(audio::Told::DeviceTrouble) | Wake::Opened { .. } => {}
    }
    Ok(false)
}

/// Writes one message to the trusted core, at once.
/// Names the output device's thread to the trusted core, where the
/// platform makes it the browser's own (Linux), so that the broker may give
/// it real-time precedence (DEC-8106): each time a stream opens, as each has
/// a thread of its own.
fn tell_output_thread(speaker: &Speaker, output: &mut impl io::Write) -> Result<(), String> {
    match speaker.output_thread() {
        Some(thread) => tell(output, &FromSound::OutputThread { thread }),
        None => Ok(()),
    }
}

fn tell(output: &mut impl io::Write, message: &FromSound) -> Result<(), String> {
    write_from_sound(output, message).and_then(|()| output.flush().map_err(Into::into)).map_err(|error| format!("cannot write to the trusted core: {error}"))
}
