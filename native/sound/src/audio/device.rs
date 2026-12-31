//! The operating system's output device, through the helper's own
//! stream (`sound-output`, DEC-7168): opened at its own rate, in one
//! format, signed 16-bit samples in two channels, run only while a channel
//! sounds, and fed the mixers' sum.

use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex, PoisonError};

use std::sync::mpsc::SyncSender;

use sound_output::{CHANNELS, Described, Granted, Output};

use super::buffer::{Offered, Size};
use super::limiter::narrowed;
use super::{Mixers, SCRATCH_FRAMES, Shared, Told};

/// The output device, playing the mixers while a channel sounds. Dropped,
/// it stops.
pub struct Speaker {
    /// The mixers the device plays.
    pub mixers: Shared,
    /// The loudest sample rendered since it was last read, for diagnostics.
    pub peak: Arc<AtomicU16>,
    /// Wakes for [`watch`], taken once by the thread that watches.
    pub wakes: Option<Receiver<()>>,
    /// The audio thread's word that reports wait, the render budget's
    /// steps and the device's trouble (TODO-7757 step 5), taken once by
    /// the thread that passes them to the helper's loop.
    pub told: Option<Receiver<Told>>,
    stream: Output,
    playing: bool,
    /// Set when the device starts, and cleared by the stream's first
    /// buffer since: starting a stopped device can wait seconds for the
    /// sound server (TODO-8275), so the loop tells the channels sounding
    /// only once it plays ([`Told::Playing`]).
    starting: Arc<AtomicBool>,
    /// The device as it was described, for opening it again with another
    /// buffer (page-rules.md RULE-97).
    described: Described,
    /// What the device offers for its buffer, and the size it was last
    /// opened with.
    offered: Offered,
    size: Size,
    /// Where the audio thread says a buffer took longer than its own time
    /// or the device failed (RULE-97 item 3).
    trouble: SyncSender<Told>,
    /// Whether a [`Told::DeviceTrouble`] waits for the loop: the
    /// callbacks send one at a time.
    trouble_waiting: Arc<AtomicBool>,
}

impl Speaker {
    /// Opens the default output device at its own rate, stopped until a
    /// channel sounds.
    ///
    /// # Errors
    /// No output device, or one that cannot play the stream's format.
    pub fn open() -> Result<Self, String> {
        let described = sound_output::describe().map_err(|error| format!("no audio output device: {error}"))?;
        let offered = match described.granted {
            Granted::Range(least, most) => Offered::Range(least, most),
            Granted::Own => Offered::Own,
        };
        let (wake, wakes) = std::sync::mpsc::sync_channel(1);
        let (tell, told) = std::sync::mpsc::sync_channel(super::TOLD_QUEUE);
        let mut mixers = Mixers::new(described.rate_hz);
        mixers.wake = Some(wake);
        mixers.tell(tell.clone());
        let trouble_waiting = mixers.trouble_waiting();
        let mixers: Shared = Arc::new(Mutex::new(mixers));
        let peak = Arc::new(AtomicU16::new(0));
        let size = super::buffer::usual(offered, described.rate_hz);
        let starting = Arc::new(AtomicBool::new(false));
        let stream = build(&described, size, &mixers, &peak, &starting, &tell)?;
        Ok(Self {
            mixers,
            peak,
            wakes: Some(wakes),
            told: Some(told),
            stream,
            playing: false,
            starting,
            described,
            offered,
            size,
            trouble: tell,
            trouble_waiting,
        })
    }

    /// The output stream's thread, where the platform makes it the
    /// browser's own and the broker may give it precedence (DEC-8106).
    #[must_use]
    pub fn output_thread(&self) -> Option<u32> {
        self.stream.thread()
    }

    /// The loop took the [`Told::DeviceTrouble`] waiting: the callbacks
    /// may send the next.
    pub fn trouble_taken(&self) {
        self.trouble_waiting.store(false, Ordering::Relaxed);
    }

    /// What the device offers for its buffer, and its rate.
    #[must_use]
    pub const fn offered(&self) -> (Offered, u32) {
        (self.offered, self.described.rate_hz)
    }

    /// The device buffer it was last opened with.
    #[must_use]
    pub const fn size(&self) -> Size {
        self.size
    }

    /// What opens the device again with a buffer of `size` (RULE-97 item
    /// 2), to be run off the helper's loop: opening a device can take
    /// seconds on a busy machine, as the sound server makes the new stream,
    /// and the loop goes on applying the views' operations meanwhile, so a
    /// page's first notes are not held back past their time and dropped
    /// (TODO-8275). The stream it makes is stopped until [`Self::install`].
    pub fn opener(&self, size: Size) -> impl FnOnce() -> Result<Output, String> + Send + 'static {
        let (described, mixers, peak, starting, trouble) =
            (self.described, Arc::clone(&self.mixers), Arc::clone(&self.peak), Arc::clone(&self.starting), self.trouble.clone());
        move || {
            #[cfg(feature = "timed-test")]
            if protocol::timed_test::setting(protocol::timed_test::SLOW_DEVICE_REOPEN) {
                std::thread::sleep(std::time::Duration::from_millis(protocol::timed_test::SLOW_DEVICE_REOPEN_MS));
            }
            build(&described, size, &mixers, &peak, &starting, &trouble)
        }
    }

    /// Puts `stream`, opened by [`Self::opener`] with a buffer of `size`, in
    /// place of the one playing: between two buffers, the mixers and every
    /// voice in them kept as they are, so no instrument is reset, and the
    /// next buffer goes on from where the last ended, but for silence left
    /// of a block ([`Mixers::line_up`]). Running if the device ran.
    ///
    /// # Errors
    /// When the new stream will not start; the device is then stopped.
    pub fn install(&mut self, stream: Output, size: Size) -> Result<(), String> {
        // The old stream goes before the new one plays: one buffer is never
        // filled by both.
        self.stream = stream;
        self.size = size;
        self.mixers.lock().unwrap_or_else(PoisonError::into_inner).line_up();
        if self.playing
            && let Err(error) = self.stream.play()
        {
            self.playing = false;
            return Err(format!("the audio output did not start again: {error}"));
        }
        Ok(())
    }

    /// Runs the device while `playing`, and stops it otherwise. A device
    /// that cannot stop keeps running: sound matters more than the wakeups.
    /// Returns whether the device started or stopped.
    pub fn set_playing(&mut self, playing: bool) -> bool {
        if playing == self.playing {
            return false;
        }
        // Before the stream is asked to play, so that its first buffer
        // finds it set.
        self.starting.store(playing, Ordering::Relaxed);
        let result = if playing { self.stream.play() } else { self.stream.pause() };
        match result {
            Ok(()) => {
                self.playing = playing;
                true
            }
            Err(error) => {
                eprintln!("neoteletext-sound: audio output: {error}");
                false
            }
        }
    }
}

/// Microseconds in a second.
const MICROSECONDS_PER_SECOND: u128 = 1_000_000;

/// A stream on the device with a buffer of `size`, stopped, filled from
/// `mixers`.
fn build(
    described: &Described,
    size: Size,
    mixers: &Shared,
    peak: &Arc<AtomicU16>,
    starting: &Arc<AtomicBool>,
    trouble: &SyncSender<Told>,
) -> Result<Output, String> {
    let rate_hz = u128::from(described.rate_hz);
    let mixers = Arc::clone(mixers);
    let peak = Arc::clone(peak);
    let starting = Arc::clone(starting);
    let (late, failed, playing) = (trouble.clone(), trouble.clone(), trouble.clone());
    // RULE-62's stop counts the underruns the device reports (TODO-7757
    // step 3).
    let (underruns, waiting) = {
        let locked = mixers.lock().unwrap_or_else(PoisonError::into_inner);
        (locked.underruns(), locked.trouble_waiting())
    };
    let late_waiting = Arc::clone(&waiting);
    let mut scratch = vec![0_i32; SCRATCH_FRAMES];
    let size = match size {
        Size::Own => sound_output::Size::Own,
        Size::Frames(frames) => sound_output::Size::Frames(frames),
    };
    let fill = Box::new(move |data: &mut [i16]| {
        let first = starting.swap(false, Ordering::Relaxed);
        // The device slow to start (TODO-8275): its first buffer asked for
        // only after the wait the sound server made on 17 December 2026.
        #[cfg(feature = "timed-test")]
        if first && protocol::timed_test::setting(protocol::timed_test::SLOW_DEVICE_START) {
            std::thread::sleep(std::time::Duration::from_millis(protocol::timed_test::SLOW_DEVICE_START_MS));
        }
        let started = std::time::Instant::now();
        let loudest = render(&mixers, data, CHANNELS, &mut scratch);
        peak.fetch_max(loudest, Ordering::Relaxed);
        // The device plays: the loop may say what sounds. Tried again at
        // the next buffer if the queue is full, so it is never lost.
        if first && playing.try_send(Told::Playing).is_err() {
            starting.store(true, Ordering::Relaxed);
        }
        // RULE-97 item 3: a buffer that took longer to fill than its own
        // time is an overrun, told without waiting.
        let frames = u128::try_from(data.len().checked_div(CHANNELS).unwrap_or(0)).unwrap_or(u128::MAX);
        let own_us = frames.saturating_mul(MICROSECONDS_PER_SECOND).checked_div(rate_hz).unwrap_or(u128::MAX);
        if started.elapsed().as_micros() > own_us {
            tell_trouble(&late, &late_waiting);
        }
    });
    let trouble = Box::new(move |error: &str| {
        // An underrun, or any failure the device reports.
        eprintln!("neoteletext-sound: audio output: {error}");
        underruns.fetch_add(1, Ordering::Relaxed);
        tell_trouble(&failed, &waiting);
    });
    Output::open(described, size, fill, trouble).map_err(|error| format!("cannot open the audio output: {error}"))
}

/// Tells the helper's loop of the device's trouble (RULE-97 item 3),
/// unless it has yet to take the last: the loop's buffer policy needs one,
/// and a device in trouble for every buffer would otherwise fill the queue
/// the render budget's steps share (`TOLD_QUEUE`). It never blocks.
fn tell_trouble(sender: &SyncSender<Told>, waiting: &AtomicBool) {
    if !waiting.swap(true, Ordering::Relaxed) && sender.try_send(Told::DeviceTrouble).is_err() {
        waiting.store(false, Ordering::Relaxed);
    }
}

/// Fills `data`, interleaved frames of `channels`, with the mixers' mono
/// sum, resampled to the device's rate and limited (REQ-6933), in every
/// channel, and returns the loudest sample's magnitude. `scratch` holds
/// the mono sum, a piece of `data` at a time.
pub fn render(mixers: &Mutex<Mixers>, data: &mut [i16], channels: usize, scratch: &mut [i32]) -> u16 {
    let mut loudest = 0;
    let channels = channels.max(1);
    let sum = scratch;
    let frames_per_piece = sum.len().max(1);
    let mut mixers = mixers.lock().unwrap_or_else(PoisonError::into_inner);
    for piece in data.chunks_mut(frames_per_piece.saturating_mul(channels)) {
        let frames = piece.len().checked_div(channels).unwrap_or(0);
        let Some(mono) = sum.get_mut(..frames) else { return loudest };
        mixers.render(mono);
        for (frame, &sample) in piece.chunks_mut(channels).zip(mono.iter()) {
            let sample = narrowed(sample);
            loudest = loudest.max(sample.unsigned_abs());
            frame.fill(sample);
        }
    }
    // RULE-66: the first sample of a note that is not silence is in `data`,
    // handed to the device as this returns; and the size the device fills,
    // which RULE-64's bound follows.
    #[cfg(feature = "timed-test")]
    if mixers.take_note_handed() {
        let frames = data.len().checked_div(channels).unwrap_or(0);
        protocol::timed_test::mark("sound", "sample", std::time::Instant::now(), format_args!("{frames}"));
    }
    loudest
}
