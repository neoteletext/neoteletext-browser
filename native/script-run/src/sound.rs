//! The sound of a run: the sound helper's own mixer
//! (`sound::audio::Mixers`), given the voice operations the decoder's
//! engine gives, those of the page's own records and those a script's
//! batch asks for as the decoder carries them out, and rendered one
//! tick's samples at a time into a WAV file (script-api.md section 16).
//! No device is opened and no clock read: a tick is always
//! [`SAMPLES_PER_TICK`] samples.
//!
//! The mixer meters what it renders as it does in the sound helper: a
//! watch list given it is read once a tick's samples are rendered, and
//! its report is what the scripts' watched values read at the next step
//! (script-api.md section 3.5.8, RULE-33). Every report it makes is the
//! run's to take ([`Speaker::reports`]), as the sound helper tells each
//! to the trusted core.

use std::sync::{Arc, Mutex, PoisonError};

use protocol::audio::{Audio, WatchSlot};
use protocol::sound::FromSound;
use sound::audio::{Deadlines, Link, Mixers, apply, render};

use crate::limits::{BYTES_PER_SAMPLE, SAMPLE_RATE_HZ, SAMPLES_PER_TICK, WAV_HEADER_BYTES};

/// The view a run's sounds play in: the runner has one.
pub const VIEW: u32 = 1;
/// The frames the mixer's scratch holds: one tick's.
const SCRATCH_FRAMES: usize = SAMPLES_PER_TICK;
/// WAV's format code for linear PCM, its channel count here and its bits
/// a sample.
const WAV_PCM: u16 = 1;
/// See [`WAV_PCM`].
const WAV_CHANNELS: u16 = 1;
/// See [`WAV_PCM`].
const WAV_BITS: u16 = 16;
const _: () = assert!(WAV_BITS as usize == BYTES_PER_SAMPLE * 8);
/// The bytes of the format chunk's body.
const WAV_FORMAT_BYTES: u32 = 16;

/// The mixer and everything it has rendered.
pub struct Speaker {
    mixers: Mutex<Mixers>,
    /// The link to the instruments, whose failure is the sound helper's
    /// error line "the instrument process failed": none when the
    /// instruments could not be started.
    instruments: Result<Arc<Link>, String>,
    scratch: Vec<i32>,
    /// Everything rendered, while it is kept for the WAV file.
    samples: Vec<i16>,
    /// Whether [`Self::samples`] keeps what is rendered: `run` keeps it
    /// for its WAV file; `render` hands each tick's on as it comes.
    keep: bool,
    /// The tick just rendered.
    block: Vec<i16>,
    /// The loudest sample so far.
    pub peak: u16,
    /// The voice operations given to the mixer.
    pub operations: u64,
}

impl Default for Speaker {
    fn default() -> Self {
        Self::new(false)
    }
}

impl Speaker {
    /// A silent mixer. `offline` is `render`'s: no device waits for its
    /// sound (script-api.md section 3.5.11), so an instrument's block is
    /// waited for however long it takes and nothing is kept; `run` keeps
    /// what it renders for its WAV file.
    #[must_use]
    pub fn new(offline: bool) -> Self {
        let mut mixers = Mixers::new(SAMPLE_RATE_HZ);
        // A page's local sounds, rendered by the instruments on a thread of
        // the runner's own (DEC-7605). No device waits for a block here, so
        // the link waits as long as one takes; without it a local sound is
        // refused and the rest plays.
        let deadlines = if offline { Deadlines::OFFLINE } else { Deadlines::PATIENT };
        let instruments = instruments::in_thread().map(|(requests, replies)| Link::new(requests, replies, deadlines)).map_err(|error| error.to_string());
        if let Ok(link) = &instruments {
            mixers.attach(VIEW, Arc::clone(link));
        }
        Self {
            mixers: Mutex::new(mixers),
            instruments,
            scratch: vec![0; SCRATCH_FRAMES.saturating_mul(2)],
            samples: Vec::new(),
            keep: !offline,
            block: vec![0; SAMPLES_PER_TICK],
            peak: 0,
            operations: 0,
        }
    }

    /// A voice operation the decoder's engine gave: from the page's own
    /// records, or from a script's sound operation as the decoder
    /// carried it out (`Engine::script_sound`).
    /// What of a local sound the mixer refused (section 3.5.10): its
    /// audio channel, its device and what. The runner's link waits as long
    /// as a block takes and never overruns (`Deadlines::PATIENT`), so the
    /// render budget never steps a run's sounds down: what is rendered
    /// does not depend on the machine's load.
    pub fn voice(&mut self, audio: Audio) -> Option<(u8, u16, protocol::script::Refusal)> {
        self.operations = self.operations.saturating_add(1);
        apply(&self.mixers, VIEW, audio)
    }

    /// The watch list the mixer meters, replacing the one before, as the
    /// trusted core gives the sound helper the open page's (RULE-33 item
    /// 2). It is no voice operation, so it is not counted as one.
    pub fn watch(&mut self, slots: Vec<WatchSlot>) {
        let _refused = apply(&self.mixers, VIEW, Audio::Watch(slots));
    }

    /// Every report the mixer made since the last call, in order, as the
    /// sound helper tells each to the trusted core: among them the
    /// metered report of its watch list (RULE-33 item 3).
    pub fn reports(&mut self) -> Vec<FromSound> {
        self.mixers.lock().unwrap_or_else(PoisonError::into_inner).take_reports()
    }

    /// What in the browser would be the sound helper's error line about
    /// the instruments (REQ-8058 part 1): none could be started, so a
    /// page's local sounds are silent, or the link to them failed.
    #[must_use]
    pub fn instruments_failed(&self) -> Option<String> {
        match &self.instruments {
            Err(error) => Some(format!("no instrument process, so no local sounds: {error}")),
            Ok(link) if link.failed() => Some("the instrument process failed: local sounds are silent".to_owned()),
            Ok(_) => None,
        }
    }

    /// Renders one tick's samples; gives them and their loudest.
    pub fn tick(&mut self) -> (&[i16], u16) {
        self.block.fill(0);
        let peak = render(&self.mixers, &mut self.block, usize::from(WAV_CHANNELS), &mut self.scratch);
        self.peak = self.peak.max(peak);
        if self.keep {
            self.samples.extend_from_slice(&self.block);
        }
        (&self.block, peak)
    }

    /// Everything rendered, as a WAV file: mono, 16-bit, 48 kHz.
    #[must_use]
    pub fn wav(&self) -> Vec<u8> {
        let mut out = wav_header(self.samples.len());
        out.reserve(self.samples.len().saturating_mul(BYTES_PER_SAMPLE));
        for sample in &self.samples {
            out.extend_from_slice(&sample.to_le_bytes());
        }
        out
    }
}

/// The header of a WAV file of `samples` samples: mono, 16-bit, 48 kHz,
/// [`WAV_HEADER_BYTES`] long.
#[must_use]
pub fn wav_header(samples: usize) -> Vec<u8> {
    let data_bytes = u32::try_from(samples.saturating_mul(BYTES_PER_SAMPLE)).unwrap_or(u32::MAX);
    let frame_bytes = WAV_CHANNELS.saturating_mul(WAV_BITS / 8);
    let mut out = Vec::with_capacity(WAV_HEADER_BYTES);
    out.extend_from_slice(b"RIFF");
    // The RIFF chunk holds everything after its own eight bytes.
    out.extend_from_slice(&data_bytes.saturating_add(u32::try_from(WAV_HEADER_BYTES.saturating_sub(8)).unwrap_or(0)).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&WAV_FORMAT_BYTES.to_le_bytes());
    out.extend_from_slice(&WAV_PCM.to_le_bytes());
    out.extend_from_slice(&WAV_CHANNELS.to_le_bytes());
    out.extend_from_slice(&SAMPLE_RATE_HZ.to_le_bytes());
    out.extend_from_slice(&SAMPLE_RATE_HZ.saturating_mul(u32::from(frame_bytes)).to_le_bytes());
    out.extend_from_slice(&frame_bytes.to_le_bytes());
    out.extend_from_slice(&WAV_BITS.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    debug_assert_eq!(out.len(), WAV_HEADER_BYTES);
    out
}
