//! Sound files and streams for JavaScript pages (the script API's
//! specification version 2, sections 3.5, 10.6, 11.2, 12.5 and 12.8;
//! DEC-7649, TODO-7650): their bounds, the reports a step carries of them,
//! and the messages by which a decoder has the fetcher read them.
//!
//! - **Names, never addresses** (REQ-2948, P9). Every message carries a
//!   sound file's name as the engine's [`SoundName`], whose one reader is
//!   the grammar of section 12.2, and never an address: only the fetcher
//!   joins a name to the channel's folder.
//! - **The same messages on both legs.** A decoder's [`SoundAsk`] reaches
//!   the trusted core as a report, which counts it and sends the same
//!   message on to the channel's fetcher; the fetcher's [`SoundAnswer`]
//!   comes back to the core, which sends it on to the decoder. Each has
//!   one writer and one strict reader here.
//! - **A file's bytes are untrusted** wherever they travel: the decoder
//!   alone reads them, with the engine's record readers.

use std::ops::RangeInclusive;

use neoteletext_audio::{LIVE_RING_BLOCKS, MAX_RECORD, MIN_OPUS_DECODERS, OPUS_FRAME_SAMPLES, OPUS_RATE};
pub use neoteletext_core::consts::{MAX_SOUND_FILE_BYTES, MAX_SOUND_NAME, MAX_SOUNDS_PER_FILE};
use neoteletext_core::types::SoundName;

use super::{MAX_BOUND_NAME_BYTES, check_bound_name, check_plain};

/// The longest label of a sound or of a stream's metadata, in bytes of
/// UTF-8: the audio format's (`neoteletext_audio::record::MAX_LABEL`, 64,
/// REQ-AUD-004), which the sound files and streams carry. It is not the
/// renderers' `MAX_LABEL_BYTES` (255 since the engine's DEC-7745): twelve
/// reports of 32 sounds each at 255 bytes would not fit a step's payload.
pub const MAX_SOUND_LABEL_BYTES: usize = neoteletext_audio::record::MAX_LABEL;
use crate::coded::coded;
use crate::{Fields, ProtocolError, push_bytes, push_count};

/// Sound files a manifest's `sounds` names, and sound files a container
/// holds loaded at once (section 10.6).
pub const MAX_SOUND_FILES: usize = 16;
/// Of [`MAX_SOUND_FILES`], the loads the channel's context always has
/// room for.
pub const CHANNEL_SHARE_SOUND_FILES: usize = 4;
/// The receiver's handles a container's loaded sounds are given, banks
/// included (DEC-7649 choice (b)): 63 handles.
pub const SCRIPT_SOUND_HANDLES: RangeInclusive<u8> = 192..=254;
/// The receiver's handle of a container's stream.
pub const SCRIPT_STREAM_HANDLE: u8 = 255;
/// Every handle the receiver keeps for the scripts: no page file and no
/// `index.t42` may write one (`Receiver::reserve`).
pub const SCRIPT_HANDLES: RangeInclusive<u8> = *SCRIPT_SOUND_HANDLES.start()..=SCRIPT_STREAM_HANDLE;
const _: () = assert!(*SCRIPT_SOUND_HANDLES.end() as u16 + 1 == SCRIPT_STREAM_HANDLE as u16);
/// Of [`SCRIPT_SOUND_HANDLES`], the handles the channel's context always
/// has room for.
pub const CHANNEL_SHARE_SOUND_HANDLES: usize = 16;
/// The decoded length of every loaded sampled sound of a container
/// together, in seconds: what one channel's share of the sound helper
/// ([`crate::audio::MAX_HELD_SAMPLES`], the per-identity figure DEC-7904
/// item 14 keeps) holds at the highest rate, the mix's, 349 seconds, since
/// the sounds are held in the sound helper under the container's channel
/// (script-api.md section 10.6, starred; gap M8). It was a round 180.
#[expect(clippy::cast_possible_truncation, reason = "349 seconds, asserted below to fit with the rate")]
pub const MAX_LOADED_SOUND_SECONDS: u32 = (crate::audio::MAX_HELD_SAMPLES / crate::audio::HIGHEST_RATE_HZ as u64) as u32;
const _: () = assert!(
    MAX_LOADED_SOUND_SECONDS as u64 * crate::audio::HIGHEST_RATE_HZ as u64 <= crate::audio::MAX_HELD_SAMPLES,
    "the loaded seconds fit in a channel's share"
);
/// Sound-file loads a container has asked for and not yet had.
pub const MAX_SOUND_LOADS_IN_FLIGHT: usize = 2;
/// Sound-file loads a container may ask for in a second.
pub const MAX_SOUND_LOADS_PER_SECOND: u32 = 4;
/// Streams open in a container at once: one of the receiver's Opus
/// decoders stays free for stored sounds.
///
/// The receiver's own decoders (`MIN_OPUS_DECODERS`): the decoder lends
/// it none, so its published `ReceiverLimits::opus_decoders` is that
/// figure, asserted in the decoder. Sizing the streams from memory (gap
/// M8) waits on the decoder lending decoders and the script host taking
/// the count at run time in place of this constant.
pub const MAX_STREAMS: usize = MIN_OPUS_DECODERS - 1;
const _: () = assert!(MAX_STREAMS >= 1);
/// The longest stream, in seconds: four hours.
pub const MAX_STREAM_SECONDS: u32 = 14_400;
/// Milliseconds in a second.
pub const MILLISECONDS_PER_SECOND: u32 = 1_000;
/// The milliseconds of one block of a stream: one Opus frame (20).
pub const BLOCK_MILLISECONDS: u32 = OPUS_FRAME_SAMPLES * MILLISECONDS_PER_SECOND / OPUS_RATE;
const _: () = assert!(BLOCK_MILLISECONDS * OPUS_RATE == OPUS_FRAME_SAMPLES * MILLISECONDS_PER_SECOND);
/// The longest stream, in milliseconds: the furthest a seek reaches.
pub const MAX_STREAM_MILLISECONDS: u32 = MAX_STREAM_SECONDS * MILLISECONDS_PER_SECOND;
/// The most blocks a stream file holds (`TAG_STREAM_BLOCKS`).
pub const MAX_STREAM_BLOCKS: u32 = MAX_STREAM_MILLISECONDS / BLOCK_MILLISECONDS;
/// The longest stream file, in bytes: every block in a record of its own
/// would take no more, with its OBJECT before them. A place or a length a
/// fetcher or a decoder gives beyond it is refused.
pub const MAX_STREAM_FILE_BYTES: u64 = (MAX_STREAM_BLOCKS as u64 + 1) * MAX_RECORD as u64;
/// The decoder's buffer of a stream's fetched bytes, and the most credit
/// it grants the fetcher.
pub const STREAM_BUFFER_BYTES: usize = 65_536;
/// The lead a playing stream holds on average: the blocks pushed ahead of
/// what is heard, in milliseconds. It is the sound helper's target for a
/// live sound (the engine mixer's `STREAM_TARGET_MS`, asserted equal in
/// the sound helper), because the mixer trims a live sound's rate to keep
/// that much buffered: a lead held higher on average was played away
/// faster than the stream's own rate until it came down to the target,
/// and the stream was heard early by the difference (TODO-7928).
pub const STREAM_LEAD_MS: u32 = 400;
/// The least lead of a playing stream, at which the feeder pushes again:
/// half a push below [`STREAM_LEAD_MS`], so that pushes of
/// [`STREAM_PUSH_BLOCKS`] made when it is reached hold the lead's average
/// at [`STREAM_LEAD_MS`].
pub const STREAM_LEAD_MIN_MS: u32 = STREAM_LEAD_MS - STREAM_PUSH_MS / 2;
/// The most lead: half a push above [`STREAM_LEAD_MS`].
pub const STREAM_LEAD_MAX_MS: u32 = STREAM_LEAD_MS + STREAM_PUSH_MS / 2;
/// The milliseconds of one push of [`STREAM_PUSH_BLOCKS`].
const STREAM_PUSH_MS: u32 = STREAM_PUSH_BLOCKS as u32 * BLOCK_MILLISECONDS;
const _: () = assert!(STREAM_PUSH_MS.is_multiple_of(2) && STREAM_LEAD_MAX_MS - STREAM_LEAD_MIN_MS == STREAM_PUSH_MS);
/// The receiver's ring of a live sound's blocks, which the sender does not
/// choose.
pub const STREAM_RING_BLOCKS: u16 = LIVE_RING_BLOCKS;
// The lead stays inside the receiver's ring, or blocks would be lost.
const _: () = assert!(STREAM_LEAD_MIN_MS < STREAM_LEAD_MAX_MS && STREAM_LEAD_MAX_MS < STREAM_RING_BLOCKS as u32 * BLOCK_MILLISECONDS);
/// Blocks in each DATA record the stream feeder pushes: 100 milliseconds.
pub const STREAM_PUSH_BLOCKS: u16 = 5;
/// Ticks between a playing stream's `timeupdate` reports.
pub const STREAM_REPORT_TICKS: u32 = 6;
/// Stream opens, plays after a pause and seeks a container may make in a
/// second.
pub const MAX_STREAM_REQUESTS_PER_SECOND: u32 = 4;
/// The most a fetcher reads and discards to reach a place of a stream file
/// when the server ignores `Range`.
pub const MAX_STREAM_DISCARD_BYTES: u64 = 8 * 1024 * 1024;
/// The cues, ends, loads and stream states one step reports.
pub const MAX_SOUND_REPORTS: usize = 12;
/// The most bytes of a sound file in one message.
pub const MAX_SOUND_PIECE_BYTES: usize = 128 * 1024;
/// The most bytes of a stream file in one message.
pub const MAX_STREAM_PIECE_BYTES: usize = 64 * 1024;
/// A play's flag: the sound repeats until its voice is stopped (the audio
/// profile's `FLAG_LOOP`).
pub const PLAY_LOOP: u8 = 1;
/// A play's flag: it starts when the voice's sound ends.
pub const PLAY_AFTER: u8 = 2;
/// A stream open's flag: it opens paused.
pub const STREAM_PAUSED: u8 = 1;
/// The slowest a stream plays, in hundredths of its own speed, its pitch
/// kept (script-api.md section 10.6; DEC-8300 item 5, DEC-8301 item 1):
/// the engine's time stretcher's `STRETCH_RATE_LEAST`, asserted equal in
/// the decoder, which runs it.
pub const MIN_STREAM_RATE: u16 = 50;
/// The fastest a stream plays, in hundredths: the stretcher's
/// `STRETCH_RATE_MOST`.
pub const MAX_STREAM_RATE: u16 = 200;
/// A stream's own speed, in hundredths: the stretcher's
/// `STRETCH_RATE_UNIT`, at which it passes the samples as they are.
pub const STREAM_RATE_UNIT: u16 = 100;
const _: () = assert!(MIN_STREAM_RATE < STREAM_RATE_UNIT && STREAM_RATE_UNIT < MAX_STREAM_RATE);
/// The milliseconds of decoded stream one peak covers (script-api.md
/// section 10.6; DEC-8300 item 7, DEC-8301 item 4): two of the engine's
/// 20-millisecond Opus frames.
pub const STREAM_PEAK_MS: u32 = 40;
/// The most peaks kept of one stream: a longer stream's span is the least
/// whole number of blocks that keeps it within them.
pub const STREAM_PEAK_SPANS: u32 = 16_384;
/// The most spans one report of peaks carries (event 26); the rest follow.
pub const STREAM_PEAKS_PER_REPORT: usize = 512;
/// The most values one `SoundStream.peaks` call answers.
pub const MAX_STREAM_PEAKS: u32 = 4_096;
const _: () = assert!(STREAM_PEAK_MS.is_multiple_of(BLOCK_MILLISECONDS));

coded! {
    /// What became of a load (event 23's result).
    LoadResult, "load result" {
        /// Every sound of the file is complete in the receiver.
        Loaded = 0,
        /// The file did not arrive.
        Failed = 1,
        /// The file breaks a rule of a sound file.
        Refused = 2,
        /// Loading it would pass a bound.
        Bound = 3,
        /// It was released, or its context ended, first.
        Cancelled = 4,
    }
}

coded! {
    /// A stream's state (event 24's).
    StreamState, "stream state" {
        /// Its first record was read: its label and duration are known.
        Metadata = 1,
        /// It sounds.
        Playing = 2,
        /// It should sound and has no blocks.
        Waiting = 3,
        /// It was paused.
        Paused = 4,
        /// A seek reached its place.
        Seeked = 5,
        /// It plays on: a `timeupdate`.
        Progress = 6,
        /// It played to its end.
        Ended = 7,
        /// It failed.
        Failed = 8,
        /// It was stopped.
        Stopped = 9,
        /// Its playback rate changed: a `ratechange`, reported at the step
        /// after the change (DEC-8300 item 5).
        RateChanged = 10,
    }
}

coded! {
    /// What a script does to its stream (operation 39).
    StreamControl, "stream control" {
        /// Play from where it is.
        Play = 1,
        /// Pause where it is.
        Pause = 2,
        /// Go to a place, in milliseconds.
        Seek = 3,
        /// End it.
        Stop = 4,
        /// Set its gain.
        Gain = 5,
        /// Set its playback rate, in hundredths, [`MIN_STREAM_RATE`] to
        /// [`MAX_STREAM_RATE`] (DEC-8300 item 5).
        Rate = 6,
    }
}

coded! {
    /// Why the fetcher could not read a sound file or a stream file, for
    /// the developer log: the script is told no more than that it failed.
    FetchFailure, "fetch failure" {
        /// The network, or the server, failed.
        Network = 1,
        /// The server answered with a status that is no file.
        Status = 2,
        /// The file was not served with a sound file's media type.
        MediaType = 3,
        /// It is longer than its bound.
        TooLarge = 4,
        /// The channel's policy refused the address.
        Refused = 5,
        /// A ranged answer did not start at the place asked for, or the
        /// place was further than a fetcher discards.
        Range = 6,
    }
}

/// One playable sound of a load, as the script is told of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedSound {
    /// Its handle, one of [`SCRIPT_SOUND_HANDLES`].
    pub handle: u8,
    /// Its length, in whole milliseconds; 0 for a local instrument.
    pub duration_ms: u32,
    /// Its OBJECT's codec code (the engine's `Codec::code`; version 3,
    /// script-api.md section 3.5.8, the engine's `sound_file::Found`).
    pub codec: u8,
    /// Its variant: the OBJECT's variant tag, or for the synth6581 family
    /// the chip (version 3).
    pub variant: u8,
    /// Whether it is a local sound, which a play starts and answers with
    /// its object (version 3).
    pub local: bool,
    /// Its label: plain text of at most [`MAX_SOUND_LABEL_BYTES`], not empty.
    pub label: String,
}

/// What became of a load, with what the script is told of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadOutcome {
    /// Loaded: its playable sounds, in the file's order, at most
    /// [`MAX_SOUNDS_PER_FILE`].
    Loaded(Vec<LoadedSound>),
    /// The file did not arrive.
    Failed,
    /// The file breaks a rule.
    Refused,
    /// The bound it would pass, by name.
    Bound(String),
    /// Released, or its context ended, first.
    Cancelled,
}

impl LoadOutcome {
    /// The result event 23 gives.
    #[must_use]
    pub const fn result(&self) -> LoadResult {
        match self {
            Self::Loaded(_) => LoadResult::Loaded,
            Self::Failed => LoadResult::Failed,
            Self::Refused => LoadResult::Refused,
            Self::Bound(_) => LoadResult::Bound,
            Self::Cancelled => LoadResult::Cancelled,
        }
    }
}

/// A stream's state as a step reports it (event 24).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamReport {
    /// The stream's id, as the script host gave it.
    pub stream: u8,
    /// Its state.
    pub state: StreamState,
    /// Its place, in milliseconds, at most [`MAX_STREAM_MILLISECONDS`].
    pub position_ms: u32,
    /// Its length, in milliseconds, once known.
    pub duration_ms: Option<u32>,
    /// What is held ahead of its place, in milliseconds.
    pub buffered_ms: u32,
    /// Its label, with [`StreamState::Metadata`] only: plain text of at
    /// most [`MAX_SOUND_LABEL_BYTES`].
    pub label: String,
}

/// The reports' forms, beside a voice's cue (1) and end (2) and a refusal
/// (5).
pub(super) const REPORT_LOADED: u8 = 3;
pub(super) const REPORT_STREAM: u8 = 4;
pub(super) const REPORT_PEAKS: u8 = 6;
/// The bytes of a report at its longest, for the step's own bound.
pub(super) const MAX_REPORT_BYTES: usize = 1 + 2 + 1 + 2 + MAX_SOUNDS_PER_FILE * (1 + 4 + 3 + 4 + MAX_SOUND_LABEL_BYTES) + 4 + MAX_BOUND_NAME_BYTES;
/// Event 24 gives a stream's duration as −1 while it is unknown: a length
/// past the longest stream says so on the wire.
const NO_DURATION: u32 = u32::MAX;
const _: () = assert!(NO_DURATION > MAX_STREAM_MILLISECONDS);

fn hold(condition: bool, what: &'static str) -> Result<(), ProtocolError> {
    if condition { Ok(()) } else { Err(ProtocolError::BadValue(what)) }
}

fn check_label(label: &str) -> Result<(), ProtocolError> {
    check_plain(label, MAX_SOUND_LABEL_BYTES, "sound label")
}

impl LoadOutcome {
    fn check(&self) -> Result<(), ProtocolError> {
        match self {
            Self::Loaded(sounds) => {
                hold(sounds.len() <= MAX_SOUNDS_PER_FILE, "too many loaded sounds")?;
                for sound in sounds {
                    hold(SCRIPT_SOUND_HANDLES.contains(&sound.handle), "loaded handle")?;
                    hold(!sound.label.is_empty(), "sound label")?;
                    check_label(&sound.label)?;
                }
                Ok(())
            }
            Self::Bound(name) => check_bound_name(name),
            Self::Failed | Self::Refused | Self::Cancelled => Ok(()),
        }
    }
}

/// Writes a load's report after its form.
pub(super) fn push_loaded(payload: &mut Vec<u8>, load: u16, outcome: &LoadOutcome) -> Result<(), ProtocolError> {
    outcome.check()?;
    payload.extend_from_slice(&load.to_be_bytes());
    payload.push(outcome.result().code());
    match outcome {
        LoadOutcome::Loaded(sounds) => {
            push_count(payload, sounds.len(), MAX_SOUNDS_PER_FILE, "too many loaded sounds")?;
            for sound in sounds {
                payload.push(sound.handle);
                payload.extend_from_slice(&sound.duration_ms.to_be_bytes());
                payload.extend_from_slice(&[sound.codec, sound.variant, u8::from(sound.local)]);
                push_bytes(payload, sound.label.as_bytes())?;
            }
            Ok(())
        }
        LoadOutcome::Bound(name) => push_bytes(payload, name.as_bytes()),
        LoadOutcome::Failed | LoadOutcome::Refused | LoadOutcome::Cancelled => Ok(()),
    }
}

/// Reads a load's report after its form.
pub(super) fn read_loaded(fields: &mut Fields<'_>) -> Result<(u16, LoadOutcome), ProtocolError> {
    let load = fields.u16()?;
    let outcome = match LoadResult::of(fields.u8()?)? {
        LoadResult::Loaded => {
            let count = fields.count_u16(MAX_SOUNDS_PER_FILE, "too many loaded sounds")?;
            let mut sounds = Vec::with_capacity(count);
            for _ in 0..count {
                let (handle, duration_ms, codec, variant) = (fields.u8()?, fields.u32()?, fields.u8()?, fields.u8()?);
                let local = match fields.u8()? {
                    0 => false,
                    1 => true,
                    _ => return Err(ProtocolError::BadValue("loaded sound's local flag")),
                };
                sounds.push(LoadedSound { handle, duration_ms, codec, variant, local, label: fields.string(MAX_SOUND_LABEL_BYTES, "sound label")? });
            }
            LoadOutcome::Loaded(sounds)
        }
        LoadResult::Failed => LoadOutcome::Failed,
        LoadResult::Refused => LoadOutcome::Refused,
        LoadResult::Bound => LoadOutcome::Bound(fields.string(MAX_BOUND_NAME_BYTES, "bound name")?),
        LoadResult::Cancelled => LoadOutcome::Cancelled,
    };
    outcome.check()?;
    Ok((load, outcome))
}

impl StreamReport {
    fn check(&self) -> Result<(), ProtocolError> {
        hold(self.position_ms <= MAX_STREAM_MILLISECONDS && self.duration_ms.is_none_or(|duration| duration <= MAX_STREAM_MILLISECONDS), "stream place")?;
        hold(self.label.is_empty() || self.state == StreamState::Metadata, "stream label")?;
        check_label(&self.label)
    }

    pub(super) fn write(&self, payload: &mut Vec<u8>) -> Result<(), ProtocolError> {
        self.check()?;
        payload.extend_from_slice(&[self.stream, self.state.code()]);
        for number in [self.position_ms, self.duration_ms.unwrap_or(NO_DURATION), self.buffered_ms] {
            payload.extend_from_slice(&number.to_be_bytes());
        }
        push_bytes(payload, self.label.as_bytes())
    }

    pub(super) fn read(fields: &mut Fields<'_>) -> Result<Self, ProtocolError> {
        let stream = fields.u8()?;
        let state = StreamState::of(fields.u8()?)?;
        let position_ms = fields.u32()?;
        let duration_ms = Some(fields.u32()?).filter(|&duration| duration != NO_DURATION);
        let report = Self { stream, state, position_ms, duration_ms, buffered_ms: fields.u32()?, label: fields.string(MAX_SOUND_LABEL_BYTES, "stream label")? };
        report.check()?;
        Ok(report)
    }
}

/// The peaks of a run of a stream's spans, as the decoder decoded them
/// (event 26; script-api.md section 3.5.9, DEC-8300 item 7): each the
/// largest magnitude of the span's samples before any time stretching, 0
/// to 255 on RULE-32's scale.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamPeaks {
    /// The stream.
    pub stream: u8,
    /// The first span's index from the stream's start.
    pub first: u32,
    /// The milliseconds a span covers: [`STREAM_PEAK_MS`], or a longer
    /// whole number of blocks for a stream of more than
    /// [`STREAM_PEAK_SPANS`] of those.
    pub span_ms: u32,
    /// The spans' peaks, 1 to [`STREAM_PEAKS_PER_REPORT`], within the
    /// first [`STREAM_PEAK_SPANS`].
    pub peaks: Vec<u8>,
}

impl StreamPeaks {
    fn check(&self) -> Result<(), ProtocolError> {
        let count = u32::try_from(self.peaks.len()).unwrap_or(u32::MAX);
        hold(!self.peaks.is_empty() && self.peaks.len() <= STREAM_PEAKS_PER_REPORT, "stream peaks")?;
        hold(self.first.checked_add(count).is_some_and(|end| end <= STREAM_PEAK_SPANS), "stream peaks' spans")?;
        hold(self.span_ms >= STREAM_PEAK_MS && self.span_ms <= MAX_STREAM_MILLISECONDS && self.span_ms.is_multiple_of(BLOCK_MILLISECONDS), "stream peaks' span")
    }

    pub(super) fn write(&self, payload: &mut Vec<u8>) -> Result<(), ProtocolError> {
        self.check()?;
        payload.push(self.stream);
        payload.extend_from_slice(&self.first.to_be_bytes());
        payload.extend_from_slice(&self.span_ms.to_be_bytes());
        push_bytes(payload, &self.peaks)
    }

    pub(super) fn read(fields: &mut Fields<'_>) -> Result<Self, ProtocolError> {
        let report =
            Self { stream: fields.u8()?, first: fields.u32()?, span_ms: fields.u32()?, peaks: fields.bytes(STREAM_PEAKS_PER_REPORT, "stream peaks")?.to_vec() };
        report.check()?;
        Ok(report)
    }
}

// A report of peaks is no longer than the longest report a step bounds.
const _: () = assert!(1 + 1 + 4 + 4 + 2 + STREAM_PEAKS_PER_REPORT <= MAX_REPORT_BYTES);

/// Writes a sound file's name.
pub(crate) fn push_name(payload: &mut Vec<u8>, name: &SoundName) -> Result<(), ProtocolError> {
    push_bytes(payload, name.as_bytes())
}

/// Reads a sound file's name, by section 12.2's grammar and nothing else.
pub(crate) fn read_name(fields: &mut Fields<'_>) -> Result<SoundName, ProtocolError> {
    SoundName::parse(fields.bytes(MAX_SOUND_NAME, "sound name")?).ok_or(ProtocolError::BadValue("sound name"))
}

/// What a decoder asks the channel's fetcher for, through the trusted core
/// (section 12.5 items 4 and 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoundAsk {
    /// Fetch a sound file, whole.
    Wanted {
        /// The decoder's number for the load, which the answer names.
        load: u16,
        /// The file's name.
        name: SoundName,
    },
    /// Open a request of a stream file, from a place.
    StreamOpen {
        /// The decoder's stream.
        stream: u8,
        /// The decoder's number for this request of the stream.
        request: u16,
        /// The file's name.
        name: SoundName,
        /// The byte to read from, at most [`MAX_STREAM_FILE_BYTES`].
        from_byte: u64,
    },
    /// The decoder has room for this many more bytes of the request.
    StreamMore {
        /// The stream.
        stream: u8,
        /// The request.
        request: u16,
        /// The credit, 1 to [`STREAM_BUFFER_BYTES`].
        bytes: u32,
    },
    /// Close a request.
    StreamClose {
        /// The stream.
        stream: u8,
        /// The request.
        request: u16,
    },
}

const ASK_WANTED: u8 = 1;
const ASK_STREAM_OPEN: u8 = 2;
const ASK_STREAM_MORE: u8 = 3;
const ASK_STREAM_CLOSE: u8 = 4;

impl SoundAsk {
    /// Writes the message.
    ///
    /// # Errors
    /// [`ProtocolError::BadValue`] for a field out of its bound.
    pub(crate) fn write(&self, payload: &mut Vec<u8>) -> Result<(), ProtocolError> {
        match *self {
            Self::Wanted { load, name } => {
                payload.push(ASK_WANTED);
                payload.extend_from_slice(&load.to_be_bytes());
                push_name(payload, &name)
            }
            Self::StreamOpen { stream, request, name, from_byte } => {
                hold(from_byte <= MAX_STREAM_FILE_BYTES, "stream place")?;
                payload.push(ASK_STREAM_OPEN);
                payload.push(stream);
                payload.extend_from_slice(&request.to_be_bytes());
                push_name(payload, &name)?;
                payload.extend_from_slice(&from_byte.to_be_bytes());
                Ok(())
            }
            Self::StreamMore { stream, request, bytes } => {
                hold(bytes != 0 && usize::try_from(bytes).is_ok_and(|bytes| bytes <= STREAM_BUFFER_BYTES), "stream credit")?;
                payload.push(ASK_STREAM_MORE);
                payload.push(stream);
                payload.extend_from_slice(&request.to_be_bytes());
                payload.extend_from_slice(&bytes.to_be_bytes());
                Ok(())
            }
            Self::StreamClose { stream, request } => {
                payload.push(ASK_STREAM_CLOSE);
                payload.push(stream);
                payload.extend_from_slice(&request.to_be_bytes());
                Ok(())
            }
        }
    }

    /// Reads the message, within its bounds.
    ///
    /// # Errors
    /// [`ProtocolError::BadValue`] for an unknown form or a field out of
    /// its bound.
    pub(crate) fn read(fields: &mut Fields<'_>) -> Result<Self, ProtocolError> {
        let ask = match fields.u8()? {
            ASK_WANTED => Self::Wanted { load: fields.u16()?, name: read_name(fields)? },
            ASK_STREAM_OPEN => Self::StreamOpen { stream: fields.u8()?, request: fields.u16()?, name: read_name(fields)?, from_byte: fields.u64()? },
            ASK_STREAM_MORE => Self::StreamMore { stream: fields.u8()?, request: fields.u16()?, bytes: fields.u32()? },
            ASK_STREAM_CLOSE => Self::StreamClose { stream: fields.u8()?, request: fields.u16()? },
            _ => return Err(ProtocolError::BadValue("sound ask")),
        };
        // The writer's checks, once, on what was read.
        ask.write(&mut Vec::new())?;
        Ok(ask)
    }
}

/// A piece of a sound file, as the fetcher read it: untrusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoundPiece {
    /// The decoder's number for the load.
    pub load: u16,
    /// The file's whole length, 1 to [`MAX_SOUND_FILE_BYTES`].
    pub total: u32,
    /// Where in the file these bytes begin: the pieces come in order from
    /// 0, and the file is whole when they reach `total`.
    pub offset: u32,
    /// The bytes, 1 to [`MAX_SOUND_PIECE_BYTES`].
    pub bytes: Vec<u8>,
}

/// What the channel's fetcher answers a [`SoundAsk`] with, through the
/// trusted core.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoundAnswer {
    /// A piece of a sound file.
    Piece(SoundPiece),
    /// A sound file could not be read.
    Failed {
        /// The load.
        load: u16,
        /// Why, for the developer log.
        reason: FetchFailure,
    },
    /// A request of a stream file was answered.
    StreamHead {
        /// The stream.
        stream: u8,
        /// The request.
        request: u16,
        /// The byte the pieces start at: the place asked for.
        start_byte: u64,
        /// The file's whole length, when the server said.
        total_bytes: Option<u64>,
    },
    /// Bytes of a stream file, within the credit granted.
    StreamPiece {
        /// The stream.
        stream: u8,
        /// The request.
        request: u16,
        /// The bytes, 1 to [`MAX_STREAM_PIECE_BYTES`].
        bytes: Vec<u8>,
    },
    /// The request reached the file's end.
    StreamEnd {
        /// The stream.
        stream: u8,
        /// The request.
        request: u16,
    },
    /// The request failed.
    StreamFailed {
        /// The stream.
        stream: u8,
        /// The request.
        request: u16,
        /// Why, for the developer log.
        reason: FetchFailure,
    },
}

const ANSWER_PIECE: u8 = 1;
const ANSWER_FAILED: u8 = 2;
const ANSWER_STREAM_HEAD: u8 = 3;
const ANSWER_STREAM_PIECE: u8 = 4;
const ANSWER_STREAM_END: u8 = 5;
const ANSWER_STREAM_FAILED: u8 = 6;
/// A stream head's total when the server did not say.
const NO_TOTAL: u64 = u64::MAX;
const _: () = assert!(NO_TOTAL > MAX_STREAM_FILE_BYTES);

impl SoundPiece {
    fn check(&self) -> Result<(), ProtocolError> {
        let total = usize::try_from(self.total).unwrap_or(usize::MAX);
        let end = usize::try_from(self.offset).ok().and_then(|offset| offset.checked_add(self.bytes.len()));
        hold(
            total != 0
                && total <= MAX_SOUND_FILE_BYTES
                && !self.bytes.is_empty()
                && self.bytes.len() <= MAX_SOUND_PIECE_BYTES
                && end.is_some_and(|end| end <= total),
            "sound piece",
        )
    }
}

impl SoundAnswer {
    /// Writes the message.
    ///
    /// # Errors
    /// [`ProtocolError::BadValue`] for a field out of its bound.
    pub(crate) fn write(&self, payload: &mut Vec<u8>) -> Result<(), ProtocolError> {
        match self {
            Self::Piece(piece) => {
                piece.check()?;
                payload.push(ANSWER_PIECE);
                payload.extend_from_slice(&piece.load.to_be_bytes());
                payload.extend_from_slice(&piece.total.to_be_bytes());
                payload.extend_from_slice(&piece.offset.to_be_bytes());
                push_bytes(payload, &piece.bytes)
            }
            Self::Failed { load, reason } => {
                payload.push(ANSWER_FAILED);
                payload.extend_from_slice(&load.to_be_bytes());
                payload.push(reason.code());
                Ok(())
            }
            Self::StreamHead { stream, request, start_byte, total_bytes } => {
                let total = total_bytes.unwrap_or(NO_TOTAL);
                hold(
                    *start_byte <= MAX_STREAM_FILE_BYTES && total_bytes.is_none_or(|total| total <= MAX_STREAM_FILE_BYTES && *start_byte <= total),
                    "stream head",
                )?;
                payload.extend_from_slice(&[ANSWER_STREAM_HEAD, *stream]);
                payload.extend_from_slice(&request.to_be_bytes());
                payload.extend_from_slice(&start_byte.to_be_bytes());
                payload.extend_from_slice(&total.to_be_bytes());
                Ok(())
            }
            Self::StreamPiece { stream, request, bytes } => {
                hold(!bytes.is_empty() && bytes.len() <= MAX_STREAM_PIECE_BYTES, "stream piece")?;
                payload.extend_from_slice(&[ANSWER_STREAM_PIECE, *stream]);
                payload.extend_from_slice(&request.to_be_bytes());
                push_bytes(payload, bytes)
            }
            Self::StreamEnd { stream, request } => {
                payload.extend_from_slice(&[ANSWER_STREAM_END, *stream]);
                payload.extend_from_slice(&request.to_be_bytes());
                Ok(())
            }
            Self::StreamFailed { stream, request, reason } => {
                payload.extend_from_slice(&[ANSWER_STREAM_FAILED, *stream]);
                payload.extend_from_slice(&request.to_be_bytes());
                payload.push(reason.code());
                Ok(())
            }
        }
    }

    /// Reads the message, within its bounds.
    ///
    /// # Errors
    /// [`ProtocolError::BadValue`] for an unknown form or a field out of
    /// its bound.
    pub(crate) fn read(fields: &mut Fields<'_>) -> Result<Self, ProtocolError> {
        let answer = match fields.u8()? {
            ANSWER_PIECE => {
                let (load, total, offset) = (fields.u16()?, fields.u32()?, fields.u32()?);
                let piece = SoundPiece { load, total, offset, bytes: fields.bytes(MAX_SOUND_PIECE_BYTES, "sound piece")?.to_vec() };
                piece.check()?;
                return Ok(Self::Piece(piece));
            }
            ANSWER_FAILED => Self::Failed { load: fields.u16()?, reason: FetchFailure::of(fields.u8()?)? },
            ANSWER_STREAM_HEAD => {
                let (stream, request, start_byte) = (fields.u8()?, fields.u16()?, fields.u64()?);
                Self::StreamHead { stream, request, start_byte, total_bytes: Some(fields.u64()?).filter(|&total| total != NO_TOTAL) }
            }
            ANSWER_STREAM_PIECE => {
                let (stream, request) = (fields.u8()?, fields.u16()?);
                Self::StreamPiece { stream, request, bytes: fields.bytes(MAX_STREAM_PIECE_BYTES, "stream piece")?.to_vec() }
            }
            ANSWER_STREAM_END => Self::StreamEnd { stream: fields.u8()?, request: fields.u16()? },
            ANSWER_STREAM_FAILED => Self::StreamFailed { stream: fields.u8()?, request: fields.u16()?, reason: FetchFailure::of(fields.u8()?)? },
            _ => return Err(ProtocolError::BadValue("sound answer")),
        };
        // The writer's checks, once, on what was read; a piece's bytes are
        // not copied again for them.
        match &answer {
            Self::StreamPiece { bytes, .. } => hold(!bytes.is_empty(), "stream piece")?,
            _ => answer.write(&mut Vec::new())?,
        }
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decoder::script::{ScriptOrder, ScriptReport};
    use crate::decoder::{FromDecoder, ToDecoder, read_from_core, read_from_decoder, write_to_core, write_to_decoder};
    use crate::fetcher::{FromFetcher, ToFetcher, read_from_fetcher, read_to_fetcher, write_to_core as fetcher_to_core, write_to_fetcher};
    use crate::script::{Step, read_to_host, write_to_host};

    fn name(text: &str) -> SoundName {
        SoundName::parse(text.as_bytes()).expect("a sound file's name")
    }

    fn asks() -> Vec<SoundAsk> {
        vec![
            SoundAsk::Wanted { load: u16::MAX, name: name("click.ttau") },
            SoundAsk::StreamOpen { stream: 1, request: 9, name: name("story-0001-01.ttau"), from_byte: MAX_STREAM_FILE_BYTES },
            SoundAsk::StreamMore { stream: 1, request: 9, bytes: u32::try_from(STREAM_BUFFER_BYTES).unwrap() },
            SoundAsk::StreamClose { stream: 1, request: 9 },
        ]
    }

    fn answers() -> Vec<SoundAnswer> {
        vec![
            SoundAnswer::Piece(SoundPiece { load: 1, total: u32::try_from(MAX_SOUND_FILE_BYTES).unwrap(), offset: 0, bytes: vec![7; MAX_SOUND_PIECE_BYTES] }),
            SoundAnswer::Failed { load: 1, reason: FetchFailure::MediaType },
            SoundAnswer::StreamHead { stream: 1, request: 2, start_byte: 1_013, total_bytes: Some(4_000_000) },
            SoundAnswer::StreamHead { stream: 1, request: 2, start_byte: 0, total_bytes: None },
            SoundAnswer::StreamPiece { stream: 1, request: 2, bytes: vec![1; MAX_STREAM_PIECE_BYTES] },
            SoundAnswer::StreamEnd { stream: 1, request: 2 },
            SoundAnswer::StreamFailed { stream: 1, request: 2, reason: FetchFailure::Range },
        ]
    }

    /// Every ask and answer travels each leg it takes: decoder to core,
    /// core to fetcher, fetcher to core, core to decoder.
    #[test]
    fn every_ask_and_answer_round_trips_on_each_leg() {
        for ask in asks() {
            let mut pipe = Vec::new();
            write_to_core(&mut pipe, &FromDecoder::Script(ScriptReport::Sound(ask))).unwrap();
            assert_eq!(read_from_decoder(&mut pipe.as_slice()).unwrap(), Some(FromDecoder::Script(ScriptReport::Sound(ask))));
            let mut pipe = Vec::new();
            write_to_fetcher(&mut pipe, &ToFetcher::Sound(ask)).unwrap();
            assert_eq!(read_to_fetcher(&mut pipe.as_slice()).unwrap(), Some(ToFetcher::Sound(ask)));
        }
        for answer in answers() {
            let mut pipe = Vec::new();
            fetcher_to_core(&mut pipe, &FromFetcher::Sound(answer.clone())).unwrap();
            assert_eq!(read_from_fetcher(&mut pipe.as_slice()).unwrap(), Some(FromFetcher::Sound(answer.clone())));
            let mut pipe = Vec::new();
            write_to_decoder(&mut pipe, &ToDecoder::Script(ScriptOrder::Sound(answer.clone()))).unwrap();
            assert_eq!(read_from_core(&mut pipe.as_slice()).unwrap(), Some(ToDecoder::Script(ScriptOrder::Sound(answer))));
        }
    }

    /// What breaks a bound is neither written nor read.
    #[test]
    fn an_ask_or_answer_past_a_bound_is_refused() {
        let wrong_asks = [
            SoundAsk::StreamOpen { stream: 1, request: 1, name: name("a.ttau"), from_byte: MAX_STREAM_FILE_BYTES + 1 },
            SoundAsk::StreamMore { stream: 1, request: 1, bytes: 0 },
            SoundAsk::StreamMore { stream: 1, request: 1, bytes: u32::try_from(STREAM_BUFFER_BYTES).unwrap() + 1 },
        ];
        for ask in wrong_asks {
            assert!(write_to_fetcher(&mut Vec::new(), &ToFetcher::Sound(ask)).is_err(), "{ask:?}");
        }
        let wrong_answers = [
            SoundAnswer::Piece(SoundPiece { load: 1, total: 4, offset: 2, bytes: vec![0; 3] }),
            SoundAnswer::Piece(SoundPiece { load: 1, total: 0, offset: 0, bytes: vec![] }),
            SoundAnswer::Piece(SoundPiece { load: 1, total: u32::try_from(MAX_SOUND_FILE_BYTES).unwrap() + 1, offset: 0, bytes: vec![0] }),
            SoundAnswer::StreamHead { stream: 1, request: 1, start_byte: 10, total_bytes: Some(9) },
            SoundAnswer::StreamPiece { stream: 1, request: 1, bytes: Vec::new() },
            SoundAnswer::StreamPiece { stream: 1, request: 1, bytes: vec![0; MAX_STREAM_PIECE_BYTES + 1] },
        ];
        for answer in wrong_answers {
            assert!(fetcher_to_core(&mut Vec::new(), &FromFetcher::Sound(answer.clone())).is_err(), "{answer:?}");
        }
        // A name the grammar refuses is not read, though the bytes frame.
        let mut payload = vec![ASK_WANTED, 0, 1];
        push_bytes(&mut payload, b"../x.ttau").unwrap();
        assert!(SoundAsk::read(&mut Fields::new(&payload)).is_err());
    }

    /// A step whose every sound report is the longest a load gives still
    /// fits one message.
    #[test]
    fn the_widest_sound_reports_fit_a_step() {
        let sounds: Vec<LoadedSound> = (0..MAX_SOUNDS_PER_FILE)
            .map(|place| LoadedSound {
                handle: 192 + u8::try_from(place).unwrap(),
                duration_ms: u32::MAX,
                codec: 20,
                variant: 0,
                local: true,
                label: "l".repeat(MAX_SOUND_LABEL_BYTES),
            })
            .collect();
        let step = Step {
            sound: vec![crate::script::SoundReport::Loaded { load: u16::MAX, outcome: LoadOutcome::Loaded(sounds) }; MAX_SOUND_REPORTS],
            ..Step::default()
        };
        let mut pipe = Vec::new();
        write_to_host(&mut pipe, &crate::script::ToScriptHost::Step(Box::new(step.clone()))).unwrap();
        assert_eq!(read_to_host(&mut pipe.as_slice()).unwrap(), Some(crate::script::ToScriptHost::Step(Box::new(step))));
    }
}
