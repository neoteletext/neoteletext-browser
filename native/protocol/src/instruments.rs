//! The link between the sound helper and its instrument process (DEC-7605,
//! TODO-7590). A page's local sounds (page-rules.md RULE-60, RULE-62) are
//! parsed and rendered in a process confined as a decoder is, which holds
//! no sound socket; the sound helper, which holds the sound server's
//! socket, hands it each local sound's start (its family, bank images and
//! setup block, bounded and otherwise unread) and, just in time for each
//! block the mixer pulls, that block's rule MIDI messages, and takes back
//! only fixed-format blocks: at most [`MAX_BLOCK_SAMPLES`] signed 16-bit
//! samples at the pulled rate and one meter of each part, each field
//! bounded here.
//!
//! An effect (neoteletext-common `docs/audio/effects.md`, the engine's
//! DEC-7769) is a local sound too, which makes its samples from the audio
//! channels below its own: a render request carries the newest samples
//! of the channels the effect's last block asked for ([`TapBlock`], at
//! most [`TAP_CHANNELS`] of them), and a block carries back which it wants
//! next and which channels' direct sound it replaces ([`ChannelMasks`]).
//!
//! A render request carries each message due in its block with the sample
//! it is placed at (script-api.md section 3.5.3, gap M2): its offset from
//! the block's first sample, so that the instrument process renders the
//! block in segments split at those offsets and a message scheduled to a
//! tenth of a millisecond is heard at its own sample, not at the next
//! block's start. A script's system exclusive message is placed the same
//! way, among the channel messages, through the same reader.
//!
//! The framing is the other pipes' (`framing.rs`), with a bound of its own
//! for each direction, far below theirs. A render request is written on
//! the sound helper's audio thread, which never allocates, so its placed
//! messages are gathered into a buffer of fixed size ([`PlacedBytes`]) and
//! the request is encoded into another ([`encode_render`]).

use std::io::{self, Read, Write};

use neoteletext_audio::{CHANNELS, MOST_BANKS};
use neoteletext_rules::limits::MAX_PART;

use crate::audio::{MAX_BANK_IMAGE, MAX_LOCAL_SETUP, MAX_LOCAL_SYSTEM_EXCLUSIVE, check_device_midi, check_instrument};
use crate::framing::HEADER_BYTES;
use crate::script::batch::whole_system_exclusive;
use crate::{Fields, ProtocolError, write_frame};

#[cfg(test)]
mod tests;

/// The period the instrument process's render thread asks the scheduler
/// for on macOS and Windows (DEC-8106): the output device's buffer while a
/// local sound plays, 256 frames at 48 kHz, 5.33 milliseconds (page-rules.md
/// RULE-97, the sound helper's `LOCAL_DEVICE_FRAMES` at its
/// `REFERENCE_RATE_HZ`, which it asserts this equals), as the requests
/// for it come once a buffer.
pub const RENDER_PERIOD: std::time::Duration = std::time::Duration::from_nanos(RENDER_PERIOD_NANOSECONDS);
/// [`RENDER_PERIOD`] in nanoseconds: 256 frames at 48,000 a second.
pub const RENDER_PERIOD_NANOSECONDS: u64 = 256 * 1_000_000_000 / 48_000;

/// The most samples of one block (RULE-62: "blocks of 128 samples, 2.67
/// milliseconds"): the mixer's `LOCAL_BLOCK_SAMPLES`, which the sound
/// helper asserts this equals. A request asks for 1 to this many.
pub const MAX_BLOCK_SAMPLES: usize = 128;
/// The bytes of the messages one render request places (script-api.md
/// section 3.5.3): a whole tick's sound commands of one view
/// (`SOUND_COMMAND_BUDGET`, RULE-52 item 5), every one a channel message
/// due in the same block, and one largest system exclusive message besides.
/// What is due past it waits in the sound helper's queue for the next
/// block's request, a block later. It replaces the count of 256 messages
/// (`MAX_QUEUED_MIDI`, DEC-7904 item 14): the queue is bounded in bytes
/// now (`audio::MOST_SCHEDULED_BYTES`), and a request by what it can carry.
pub const MAX_PLACED_BYTES: usize = crate::rules::SOUND_COMMAND_BUDGET as usize * PLACED_CHANNEL_BYTES + PLACED_EXCLUSIVE_HEADER + MAX_LOCAL_SYSTEM_EXCLUSIVE;
/// One placed channel message: its offset, its status and two data bytes.
const PLACED_CHANNEL_BYTES: usize = 1 + MIDI_BYTES;
/// A placed system exclusive message before its bytes: its offset, the
/// `0xF0` that tells it from a channel message, and its length.
const PLACED_EXCLUSIVE_HEADER: usize = 1 + 1 + 2;
/// The byte that begins a system exclusive message, and tells a placed
/// one from a channel message, whose status is below it (MIDI 1.0
/// Detailed Specification, table I).
const SYSTEM_EXCLUSIVE: u8 = 0xF0;
/// The most instruments one instrument process holds at once. A process
/// serves the views of one channel identity (DEC-7773 item 2), and every
/// tab a browser has (`MAX_TABS`) may show the same channel, so it is every
/// audio channel of every tab. It bounds the process's memory, not what a
/// page may play: several devices on one channel (DEC-7904 item 6) share
/// it, and the render budget (DEC-7888) bounds their time. It also bounds
/// the requests the sound helper has waiting on one process at once, one
/// for each of its devices.
pub const MAX_INSTRUMENTS: usize = crate::MAX_TABS * CHANNELS as usize;
/// The parts a meter is read for: 0 to the rule table's `MAX_PART`
/// (RULE-33 item 1).
pub const METER_PARTS: usize = MAX_PART as usize + 1;
/// The highest envelope stage a meter gives (RULE-28: 0 idle, 1 attack,
/// 2 decay, 3 sustain, 4 release); the instrument process asserts that the
/// instruments' release stage has this code.
pub const MAX_ENVELOPE_STAGE: u8 = 4;
/// The audio channels whose taps a render request may carry: every one
/// below the highest, since an effect hears only the channels numbered
/// below its own (effects.md section 2, the engine's DEC-7022 item 1), so
/// the highest channel is never heard.
pub const TAP_CHANNELS: usize = CHANNELS as usize - 1;
/// Every bit a request's tap mask may set: bit `n` is audio channel `n`.
pub const TAP_MASK_ALL: u8 = (1 << TAP_CHANNELS) - 1;
/// Every bit a block's masks may set: one for each audio channel.
pub const CHANNEL_MASK_ALL: u8 = (1 << CHANNELS) - 1;
// A mask holds a bit for each channel.
const _: () = assert!((CHANNELS as u32) <= u8::BITS);
/// The bytes of one MIDI message: its status and two data bytes.
const MIDI_BYTES: usize = 3;
/// The bytes of one part's meter: its stage, level and voice count.
const METER_BYTES: usize = 3;
/// The bytes of one sample: signed 16-bit, little-endian, as the voice
/// operations carry them (`audio.rs`).
const SAMPLE_BYTES: usize = 2;

const KIND_START: u8 = 1;
const KIND_RENDER: u8 = 2;
const KIND_END: u8 = 3;
// 6 was a system exclusive message sent at once, outside a block's
// request: such a message is placed in its block now, as a channel
// message is.
const KIND_STARTED: u8 = 4;
const KIND_BLOCK: u8 = 5;

/// A start's largest payload: its number, the instrument's four bytes, the
/// bank count, every bank after its four-byte length, and the setup block.
const MAX_START_PAYLOAD: usize = 4 + 4 + 1 + MOST_BANKS * (4 + MAX_BANK_IMAGE) + MAX_LOCAL_SETUP;
/// A render request's fixed fields: the local sound's number, the
/// sequence, the release, whether the sound plays with fewer voices, the
/// samples asked for, the placed messages' length in bytes and the tap
/// mask.
const RENDER_FIXED_PAYLOAD: usize = 4 + 4 + 1 + 1 + 2 + 2 + 1;
/// A render request's largest payload: its fixed fields, its placed
/// messages, and a whole block of every channel's taps.
const MAX_RENDER_PAYLOAD: usize = RENDER_FIXED_PAYLOAD + MAX_PLACED_BYTES + TAP_CHANNELS * MAX_BLOCK_SAMPLES * SAMPLE_BYTES;
/// The most bytes the sound helper may write in one message.
const MAX_TO_INSTRUMENTS: usize = if MAX_START_PAYLOAD > MAX_RENDER_PAYLOAD { MAX_START_PAYLOAD } else { MAX_RENDER_PAYLOAD };
const _: () = assert!(MAX_TO_INSTRUMENTS <= crate::MAX_PAYLOAD);
// The placed messages' length is a 16-bit field, and an offset a byte.
const _: () = assert!(MAX_PLACED_BYTES <= u16::MAX as usize && MAX_BLOCK_SAMPLES <= u8::MAX as usize);
// A release's offset is carried as one more than itself, 0 for none.
const _: () = assert!(MAX_BLOCK_SAMPLES < u8::MAX as usize);
/// A block's largest payload: the sequence, the count, the samples, the
/// meters and the two channel masks.
const MAX_BLOCK_PAYLOAD: usize = 4 + 2 + MAX_BLOCK_SAMPLES * SAMPLE_BYTES + METER_PARTS * METER_BYTES + 2;
/// The most bytes the instrument process may write in one message: a
/// block, which is longer than a start's answer.
const MAX_FROM_INSTRUMENTS: usize = MAX_BLOCK_PAYLOAD;
/// The most bytes of one message from the instrument process, framed: a
/// block's frame, which the instrument process writes whole in one write
/// and the sound helper's audio thread decodes in place
/// ([`decode_from_instruments`]).
pub const MAX_FROM_INSTRUMENTS_FRAME: usize = HEADER_BYTES + MAX_FROM_INSTRUMENTS;
/// The bytes a pipe writes whole, never interleaved with another write nor
/// split for a reader, on every system: POSIX's least `PIPE_BUF`
/// (`_POSIX_PIPE_BUF`, IEEE Std 1003.1, `<limits.h>`), which is macOS's own;
/// Linux's is 4,096.
const POSIX_PIPE_BUF: usize = 512;
// A block's frame goes in one write that a reader sees whole (`write(2)`:
// "Write requests of {PIPE_BUF} bytes or less shall not be interleaved"),
// so the sound helper waits for a whole answer with one readiness wait.
const _: () = assert!(MAX_FROM_INSTRUMENTS_FRAME <= POSIX_PIPE_BUF);
/// The most bytes of one render request, framed: the size of the buffer
/// the audio thread encodes it into.
pub const MAX_RENDER_BYTES: usize = HEADER_BYTES + MAX_RENDER_PAYLOAD;
/// The buffer a render request is encoded into, on the audio thread.
pub type RenderBytes = [u8; MAX_RENDER_BYTES];

/// A local sound starts: its instrument is made and given its banks and
/// setup in the instrument process (RULE-60).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    /// The sound helper's number for this local sound, which names it in
    /// every later message.
    pub local: u32,
    /// The family's codec code, 13 to 18, 20 or 21, or an effect's, 22 to
    /// 24.
    pub family: u8,
    /// The family's variant.
    pub variant: u8,
    /// The family's option byte: synth8's key mode, else 0.
    pub option: u8,
    /// synth8's split point, a MIDI key.
    pub split: u8,
    /// The bank images, bank index 0 first: at most `MOST_BANKS`, each 1
    /// to [`MAX_BANK_IMAGE`] bytes.
    pub banks: Vec<Vec<u8>>,
    /// The setup block, at most [`MAX_LOCAL_SETUP`] bytes.
    pub setup: Vec<u8>,
}

/// The taps a render request carries (effects.md section 2): for each
/// channel `mask` names, its newest samples, as many as the block asks
/// for, the oldest first, so that the last is the sample mixed just before
/// the block. Fixed in size, so that the audio thread fills it on its
/// stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TapBlock {
    /// The channels carried: bit `n` is audio channel `n`, within
    /// [`TAP_MASK_ALL`].
    pub mask: u8,
    /// Each channel's samples, of which the block's first `samples` are
    /// carried for each channel `mask` names.
    pub samples: [[i16; MAX_BLOCK_SAMPLES]; TAP_CHANNELS],
}

impl TapBlock {
    /// No taps: what an instrument's request carries, and an effect's
    /// first.
    pub const NONE: Self = Self { mask: 0, samples: [[0; MAX_BLOCK_SAMPLES]; TAP_CHANNELS] };

    /// Channel `channel`'s first `length` samples, if `mask` names it; else
    /// none.
    #[must_use]
    pub fn channel(&self, channel: usize, length: usize) -> &[i16] {
        if !names(self.mask, channel) {
            return &[];
        }
        self.samples.get(channel).and_then(|samples| samples.get(..length)).unwrap_or(&[])
    }
}

/// Whether `mask` names channel `channel`.
fn names(mask: u8, channel: usize) -> bool {
    u32::try_from(channel).ok().and_then(|channel| mask.checked_shr(channel)).is_some_and(|bits| bits & 1 == 1)
}

/// One message a render request places: a channel voice message as
/// RULE-21 allows it, or a script's system real-time message carried the
/// same way, its data bytes 0 (`audio::REAL_TIME_STATUSES`), or one whole
/// system exclusive message from a script (RULE-63's
/// `LocalSystemExclusive`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Message {
    /// A status and two data bytes: a channel voice message, or a
    /// real-time message with both data bytes 0.
    Channel([u8; 3]),
    /// The bytes after the `0xF0`: one whole message, at most
    /// [`MAX_LOCAL_SYSTEM_EXCLUSIVE`]. The instrument process checks it
    /// against the family's interface again (`watch::accepts`).
    SystemExclusive(Vec<u8>),
}

/// A message and the sample of its block it takes effect at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    /// From the block's first sample, below the samples asked for.
    pub offset: u8,
    /// The message.
    pub message: Message,
}

/// The next block of a local sound (RULE-62, script-api.md section
/// 3.5.3): the block rendered in segments, each message applied at its
/// offset in the order given, and every note released at the release's
/// offset, after the messages placed at or before it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Render {
    /// The local sound.
    pub local: u32,
    /// The request's number, which its block carries back, so that a block
    /// that came too late is told from the one awaited.
    pub sequence: u32,
    /// Every note is released at this offset: the sound was stopped,
    /// ended, replaced or paused (RULE-60, script-api.md section 3.5.2).
    pub release: Option<u8>,
    /// The render budget's first rung holds the sound to half its voices
    /// (DEC-7888 step (a), gap M6): true from the request the ladder
    /// stepped down on until the view is restored. The instrument process
    /// gives the family its "most voices" (`Instrument::set_most_voices`)
    /// when this changes.
    pub fewer_voices: bool,
    /// The samples asked for, 1 to [`MAX_BLOCK_SAMPLES`].
    pub samples: usize,
    /// The messages, their offsets never decreasing and each below
    /// `samples`, at most [`MAX_PLACED_BYTES`] as written.
    pub placed: Vec<Placed>,
    /// The taps of the channels the effect asked for, `samples` of each:
    /// boxed, since a render is read and written whole only off the audio
    /// thread, which encodes its own on its stack ([`encode_render`]).
    pub taps: Box<TapBlock>,
}

/// From the sound helper to its instrument process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToInstruments {
    /// A local sound starts.
    Start(Start),
    /// A local sound's next block.
    Render(Render),
    /// A local sound ended: its instrument is forgotten.
    End {
        /// The local sound.
        local: u32,
    },
}

/// One part's meter, as a page's rules read it (RULE-31).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PartMeter {
    /// The envelope's stage, 0 to [`MAX_ENVELOPE_STAGE`].
    pub stage: u8,
    /// The envelope's level, 0 to 255.
    pub level: u8,
    /// How many of the instrument's voices are not idle.
    pub voices: u8,
}

/// What a local sound asks of the mixer after a block (effects.md section
/// 2): an effect's channel masks, empty for an instrument. The sound helper
/// holds both to the channels below the sound's own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChannelMasks {
    /// The channels whose taps the sound wants with its next request.
    pub reads: u8,
    /// The channels whose direct sound the sound replaces (the engine's
    /// take mask, DEC-7022 item 1).
    pub take: u8,
}

/// A rendered block, fixed in size, so that it reaches the audio thread
/// without an allocation: the samples asked for, then the meter of every
/// part after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    /// The request's number.
    pub sequence: u32,
    /// How many of `samples` are the block's, 1 to [`MAX_BLOCK_SAMPLES`].
    pub count: usize,
    /// The samples, at the pulled rate (48,000 a second).
    pub samples: [i16; MAX_BLOCK_SAMPLES],
    /// Each part's meter after the block.
    pub meters: [PartMeter; METER_PARTS],
    /// What the sound asks of the mixer after the block.
    pub masks: ChannelMasks,
}

impl Block {
    /// A block of `count` samples of silence, every part idle: what the
    /// instrument process answers for a local sound it holds no instrument
    /// for.
    #[must_use]
    pub fn silent(sequence: u32, count: usize) -> Self {
        Self { sequence, count, samples: [0; MAX_BLOCK_SAMPLES], meters: [PartMeter::default(); METER_PARTS], masks: ChannelMasks::default() }
    }

    /// The block's samples.
    #[must_use]
    pub fn samples(&self) -> &[i16] {
        self.samples.get(..self.count).unwrap_or(&[])
    }
}

/// From the instrument process to the sound helper: nothing but these two.
#[allow(
    clippy::large_enum_variant,
    reason = "a block is decoded on the sound helper's audio thread by value; boxed, the audio thread would allocate and free it, and it does neither (REQ-6535)"
)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FromInstruments {
    /// The answer to a start: whether the instrument was made.
    Started {
        /// The local sound.
        local: u32,
        /// Made and set up; false for a family, variant or option the
        /// instruments do not have, or a table that is full.
        made: bool,
    },
    /// The answer to a render request.
    Block(Block),
}

/// Writes fields into a buffer of fixed size, failing rather than growing.
struct Cursor<'a> {
    bytes: &'a mut [u8],
    at: usize,
}

impl Cursor<'_> {
    fn put(&mut self, bytes: &[u8]) -> Result<(), ProtocolError> {
        let end = self.at.checked_add(bytes.len()).ok_or(ProtocolError::TooLong(usize::MAX))?;
        self.bytes.get_mut(self.at..end).ok_or(ProtocolError::TooLong(end))?.copy_from_slice(bytes);
        self.at = end;
        Ok(())
    }
}

/// The messages of one render request, placed and encoded as they are
/// gathered, in a buffer of fixed size: the sound helper's audio thread
/// gathers them without allocating (REQ-6535). Each is checked as it is
/// put; one that does not fit is refused and left to the caller.
pub struct PlacedBytes {
    bytes: [u8; MAX_PLACED_BYTES],
    length: usize,
    /// The offset of the last message put: offsets never decrease.
    last_offset: u8,
}

impl Default for PlacedBytes {
    fn default() -> Self {
        Self::new()
    }
}

impl PlacedBytes {
    /// None placed.
    #[must_use]
    pub const fn new() -> Self {
        Self { bytes: [0; MAX_PLACED_BYTES], length: 0, last_offset: 0 }
    }

    /// Forgets every message put.
    pub const fn clear(&mut self) {
        self.length = 0;
        self.last_offset = 0;
    }

    /// Whether none is placed.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.length == 0
    }

    /// The encoded messages.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.get(..self.length).unwrap_or_default()
    }

    /// The offset of the last message put, if any.
    #[must_use]
    pub const fn last_offset(&self) -> Option<u8> {
        if self.length == 0 { None } else { Some(self.last_offset) }
    }

    fn put(&mut self, offset: u8, parts: &[&[u8]]) -> Result<(), ProtocolError> {
        if usize::from(offset) >= MAX_BLOCK_SAMPLES || (self.length != 0 && offset < self.last_offset) {
            return Err(ProtocolError::BadValue("message offset"));
        }
        let mut cursor = Cursor { bytes: &mut self.bytes, at: self.length };
        let mut put = || -> Result<(), ProtocolError> {
            cursor.put(&[offset])?;
            parts.iter().try_for_each(|part| cursor.put(part))
        };
        // Nothing of a message that does not fit is kept.
        put()?;
        self.length = cursor.at;
        self.last_offset = offset;
        Ok(())
    }

    /// Places a channel voice message, or a script's real-time message, at
    /// `offset`.
    ///
    /// # Errors
    /// When it does not fit, its offset is before the last or past a
    /// block, or it is neither a message RULE-21 allows nor a real-time
    /// message a script's device takes.
    pub fn push_channel(&mut self, offset: u8, [status, data1, data2]: [u8; 3]) -> Result<(), ProtocolError> {
        check_device_midi(status, data1, data2)?;
        self.put(offset, &[&[status, data1, data2]])
    }

    /// Places a system exclusive message at `offset`: `bytes` after its
    /// `0xF0`.
    ///
    /// # Errors
    /// When it does not fit, its offset is before the last or past a
    /// block, or it is not one whole message within its bound.
    pub fn push_system_exclusive(&mut self, offset: u8, bytes: &[u8]) -> Result<(), ProtocolError> {
        if !whole_system_exclusive(bytes) || bytes.len() > MAX_LOCAL_SYSTEM_EXCLUSIVE {
            return Err(ProtocolError::BadValue("local system exclusive"));
        }
        let length = u16::try_from(bytes.len()).map_err(|_| ProtocolError::TooLong(bytes.len()))?;
        self.put(offset, &[&[SYSTEM_EXCLUSIVE], &length.to_be_bytes(), bytes])
    }

    /// Places `message` at `offset`.
    ///
    /// # Errors
    /// As [`PlacedBytes::push_channel`] and
    /// [`PlacedBytes::push_system_exclusive`].
    pub fn push(&mut self, offset: u8, message: &Message) -> Result<(), ProtocolError> {
        match message {
            Message::Channel(channel) => self.push_channel(offset, *channel),
            Message::SystemExclusive(bytes) => self.push_system_exclusive(offset, bytes),
        }
    }
}

/// Reads placed messages, each checked: offsets never decreasing and below
/// `samples`, channel messages as RULE-21 allows, system exclusive
/// messages whole and within their bound.
fn read_placed(bytes: &[u8], samples: usize) -> Result<Vec<Placed>, ProtocolError> {
    let mut fields = Fields::new(bytes);
    let mut placed = Vec::new();
    let mut last = 0_u8;
    while fields.remaining() != 0 {
        let offset = fields.u8()?;
        if usize::from(offset) >= samples || offset < last {
            return Err(ProtocolError::BadValue("message offset"));
        }
        last = offset;
        let lead = fields.u8()?;
        let message = if lead == SYSTEM_EXCLUSIVE {
            let length = usize::from(fields.u16()?);
            let bytes = fields.take(length)?;
            if !whole_system_exclusive(bytes) || bytes.len() > MAX_LOCAL_SYSTEM_EXCLUSIVE {
                return Err(ProtocolError::BadValue("local system exclusive"));
            }
            Message::SystemExclusive(bytes.to_vec())
        } else {
            let [data1, data2] = fields.array()?;
            check_device_midi(lead, data1, data2)?;
            Message::Channel([lead, data1, data2])
        };
        placed.push(Placed { offset, message });
    }
    Ok(placed)
}

/// The fixed fields of a render request, as [`Render`] holds them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderHead {
    /// The local sound.
    pub local: u32,
    /// The request's sequence number.
    pub sequence: u32,
    /// The sample every note is released at, if any.
    pub release: Option<u8>,
    /// Whether the family is held to half its voices (DEC-7888 step (a)).
    pub fewer_voices: bool,
    /// The samples asked for.
    pub samples: usize,
}

/// Encodes a render request into `out`, framed, without allocating: for the
/// sound helper's audio thread. Returns the bytes written.
///
/// # Errors
/// When a field is out of its bounds: no samples or more than
/// [`MAX_BLOCK_SAMPLES`], a message or the release placed at or past the
/// samples asked for, or a tap mask past [`TAP_MASK_ALL`].
pub fn encode_render(out: &mut RenderBytes, head: RenderHead, placed: &PlacedBytes, taps: &TapBlock) -> Result<usize, ProtocolError> {
    let RenderHead { local, sequence, release, fewer_voices, samples } = head;
    if samples == 0 || samples > MAX_BLOCK_SAMPLES {
        return Err(ProtocolError::BadValue("block samples"));
    }
    if taps.mask & !TAP_MASK_ALL != 0 {
        return Err(ProtocolError::BadValue("tap mask"));
    }
    if placed.last_offset().into_iter().chain(release).any(|offset| usize::from(offset) >= samples) {
        return Err(ProtocolError::BadValue("message offset"));
    }
    let tap_channels = usize::try_from(taps.mask.count_ones()).map_err(|_| ProtocolError::BadValue("tap mask"))?;
    let tap_bytes = tap_channels.checked_mul(samples).and_then(|count| count.checked_mul(SAMPLE_BYTES)).ok_or(ProtocolError::TooLong(usize::MAX))?;
    let messages = placed.as_bytes();
    let payload = messages.len().checked_add(RENDER_FIXED_PAYLOAD).and_then(|bytes| bytes.checked_add(tap_bytes)).ok_or(ProtocolError::TooLong(usize::MAX))?;
    let length = u32::try_from(payload).map_err(|_| ProtocolError::TooLong(payload))?;
    let samples = u16::try_from(samples).map_err(|_| ProtocolError::BadValue("block samples"))?;
    let placed_length = u16::try_from(messages.len()).map_err(|_| ProtocolError::TooLong(messages.len()))?;
    let release = release.map_or(0, |offset| offset.saturating_add(1));
    let mut cursor = Cursor { bytes: out, at: 0 };
    cursor.put(&[KIND_RENDER])?;
    cursor.put(&length.to_be_bytes())?;
    cursor.put(&local.to_be_bytes())?;
    cursor.put(&sequence.to_be_bytes())?;
    cursor.put(&[release])?;
    cursor.put(&[u8::from(fewer_voices)])?;
    cursor.put(&samples.to_be_bytes())?;
    cursor.put(&placed_length.to_be_bytes())?;
    cursor.put(&[taps.mask])?;
    cursor.put(messages)?;
    for channel in 0..TAP_CHANNELS {
        for sample in taps.channel(channel, usize::from(samples)) {
            cursor.put(&sample.to_le_bytes())?;
        }
    }
    Ok(cursor.at)
}

/// Writes one message to the instrument process; not flushed.
///
/// # Errors
/// When writing fails or the message breaks a bound.
pub fn write_to_instruments(out: &mut dyn Write, message: &ToInstruments) -> Result<(), ProtocolError> {
    let mut payload = Vec::new();
    let kind = match message {
        ToInstruments::Start(start) => {
            check_instrument(start.family, start.variant, start.option, start.split)?;
            if start.banks.len() > MOST_BANKS || start.banks.iter().any(|bank| bank.is_empty() || bank.len() > MAX_BANK_IMAGE) {
                return Err(ProtocolError::BadValue("local banks"));
            }
            if start.setup.len() > MAX_LOCAL_SETUP {
                return Err(ProtocolError::BadValue("local setup"));
            }
            payload.extend_from_slice(&start.local.to_be_bytes());
            payload.extend_from_slice(&[start.family, start.variant, start.option, start.split]);
            crate::push_count_u8(&mut payload, start.banks.len(), MOST_BANKS, "local banks")?;
            for bank in &start.banks {
                crate::push_bytes(&mut payload, bank)?;
            }
            payload.extend_from_slice(&start.setup);
            KIND_START
        }
        ToInstruments::Render(render) => {
            // Off the audio thread: both buffers on the heap.
            let mut placed = Box::new(PlacedBytes::new());
            for message in &render.placed {
                placed.push(message.offset, &message.message)?;
            }
            let mut bytes = vec![0_u8; MAX_RENDER_BYTES].into_boxed_slice();
            let fixed: &mut RenderBytes = (&mut *bytes).try_into().map_err(|_| ProtocolError::TooLong(MAX_RENDER_BYTES))?;
            let written = encode_render(
                fixed,
                RenderHead {
                    local: render.local,
                    sequence: render.sequence,
                    release: render.release,
                    fewer_voices: render.fewer_voices,
                    samples: render.samples,
                },
                &placed,
                &render.taps,
            )?;
            out.write_all(bytes.get(..written).unwrap_or_default())?;
            return Ok(());
        }
        ToInstruments::End { local } => {
            payload.extend_from_slice(&local.to_be_bytes());
            KIND_END
        }
    };
    write_frame(out, kind, &payload)
}

/// Reads one message from the sound helper, or `None` at a clean end.
///
/// # Errors
/// On input errors and any malformed or out-of-bounds message.
pub fn read_to_instruments(input: &mut dyn Read) -> Result<Option<ToInstruments>, ProtocolError> {
    let Some((kind, payload)) = read_bounded(input, MAX_TO_INSTRUMENTS)? else { return Ok(None) };
    let mut fields = Fields::new(&payload);
    let message = match kind {
        KIND_START => {
            let local = fields.u32()?;
            let (family, variant, option, split) = (fields.u8()?, fields.u8()?, fields.u8()?, fields.u8()?);
            check_instrument(family, variant, option, split)?;
            let count = fields.count_u8(MOST_BANKS, "local banks")?;
            let mut banks = Vec::with_capacity(count);
            for _ in 0..count {
                let bank = fields.bytes(MAX_BANK_IMAGE, "bank image")?;
                if bank.is_empty() {
                    return Err(ProtocolError::BadValue("bank image"));
                }
                banks.push(bank.to_vec());
            }
            let setup = fields.rest();
            if setup.len() > MAX_LOCAL_SETUP {
                return Err(ProtocolError::BadValue("local setup"));
            }
            ToInstruments::Start(Start { local, family, variant, option, split, banks, setup: setup.to_vec() })
        }
        KIND_RENDER => {
            let local = fields.u32()?;
            let sequence = fields.u32()?;
            let release = fields.u8()?.checked_sub(1);
            let fewer_voices = match fields.u8()? {
                0 => false,
                1 => true,
                _ => return Err(ProtocolError::BadValue("fewer voices")),
            };
            let samples = usize::from(fields.u16()?);
            if samples == 0 || samples > MAX_BLOCK_SAMPLES || release.is_some_and(|offset| usize::from(offset) >= samples) {
                return Err(ProtocolError::BadValue("block samples"));
            }
            let placed_length = usize::from(fields.u16()?);
            if placed_length > MAX_PLACED_BYTES {
                return Err(ProtocolError::BadValue("placed messages"));
            }
            let mask = fields.u8()?;
            if mask & !TAP_MASK_ALL != 0 {
                return Err(ProtocolError::BadValue("tap mask"));
            }
            let placed = read_placed(fields.take(placed_length)?, samples)?;
            let mut taps = Box::new(TapBlock { mask, ..TapBlock::NONE });
            for (channel, tap) in taps.samples.iter_mut().enumerate() {
                if names(mask, channel) {
                    for sample in tap.iter_mut().take(samples) {
                        *sample = i16::from_le_bytes(fields.array()?);
                    }
                }
            }
            ToInstruments::Render(Render { local, sequence, release, fewer_voices, samples, placed, taps })
        }
        KIND_END => ToInstruments::End { local: fields.u32()? },
        other => return Err(ProtocolError::UnknownKind(other)),
    };
    fields.end()?;
    Ok(Some(message))
}

/// Writes one message to the sound helper; not flushed.
///
/// # Errors
/// When writing fails or the message breaks a bound.
pub fn write_from_instruments(out: &mut dyn Write, message: &FromInstruments) -> Result<(), ProtocolError> {
    let mut payload = Vec::new();
    let kind = match message {
        FromInstruments::Started { local, made } => {
            payload.extend_from_slice(&local.to_be_bytes());
            payload.push(u8::from(*made));
            KIND_STARTED
        }
        FromInstruments::Block(block) => {
            if block.count == 0 || block.count > MAX_BLOCK_SAMPLES {
                return Err(ProtocolError::BadValue("block samples"));
            }
            if block.meters.iter().any(|meter| meter.stage > MAX_ENVELOPE_STAGE) {
                return Err(ProtocolError::BadValue("envelope stage"));
            }
            if (block.masks.reads | block.masks.take) & !CHANNEL_MASK_ALL != 0 {
                return Err(ProtocolError::BadValue("channel mask"));
            }
            payload.extend_from_slice(&block.sequence.to_be_bytes());
            payload.extend_from_slice(&u16::try_from(block.count).map_err(|_| ProtocolError::BadValue("block samples"))?.to_be_bytes());
            for sample in block.samples() {
                payload.extend_from_slice(&sample.to_le_bytes());
            }
            for meter in &block.meters {
                payload.extend_from_slice(&[meter.stage, meter.level, meter.voices]);
            }
            payload.extend_from_slice(&[block.masks.reads, block.masks.take]);
            KIND_BLOCK
        }
    };
    write_frame(out, kind, &payload)
}

/// Reads one message from the instrument process, which is untrusted, or
/// `None` at a clean end: a block is exactly its count of samples and a
/// meter of every part, each stage within its range.
///
/// # Errors
/// On input errors and any malformed or out-of-bounds message.
pub fn read_from_instruments(input: &mut dyn Read) -> Result<Option<FromInstruments>, ProtocolError> {
    let Some((kind, payload)) = read_bounded(input, MAX_FROM_INSTRUMENTS)? else { return Ok(None) };
    decode_from_payload(kind, &payload).map(Some)
}

/// Decodes the message at the front of `bytes`, read from the instrument
/// process, which is untrusted, in place: the message and the bytes its
/// frame took, or `None` while its frame is not yet whole. Nothing is
/// allocated, so the audio thread decodes its blocks itself (TODO-8086).
///
/// # Errors
/// On a frame longer than any message from the instrument process, before
/// the rest of it is awaited, and on any malformed or out-of-bounds
/// message, as [`read_from_instruments`].
pub fn decode_from_instruments(bytes: &[u8]) -> Result<Option<(FromInstruments, usize)>, ProtocolError> {
    let Some((&kind, rest)) = bytes.split_first() else { return Ok(None) };
    let Some(length) = rest.first_chunk::<{ HEADER_BYTES - 1 }>() else { return Ok(None) };
    let length = usize::try_from(u32::from_be_bytes(*length)).map_err(|_| ProtocolError::TooLong(usize::MAX))?;
    if length > MAX_FROM_INSTRUMENTS {
        return Err(ProtocolError::TooLong(length));
    }
    let Some(payload) = bytes.get(HEADER_BYTES..HEADER_BYTES.saturating_add(length)) else { return Ok(None) };
    Ok(Some((decode_from_payload(kind, payload)?, HEADER_BYTES.saturating_add(length))))
}

/// One message from the instrument process, from its kind and payload.
fn decode_from_payload(kind: u8, payload: &[u8]) -> Result<FromInstruments, ProtocolError> {
    let mut fields = Fields::new(payload);
    let message = match kind {
        KIND_STARTED => FromInstruments::Started { local: fields.u32()?, made: fields.flag("made")? },
        KIND_BLOCK => {
            let sequence = fields.u32()?;
            let count = usize::from(fields.u16()?);
            if count == 0 || count > MAX_BLOCK_SAMPLES {
                return Err(ProtocolError::BadValue("block samples"));
            }
            let mut block = Block::silent(sequence, count);
            for sample in block.samples.iter_mut().take(count) {
                *sample = i16::from_le_bytes(fields.array()?);
            }
            for meter in &mut block.meters {
                let [stage, level, voices]: [u8; METER_BYTES] = fields.array()?;
                if stage > MAX_ENVELOPE_STAGE {
                    return Err(ProtocolError::BadValue("envelope stage"));
                }
                *meter = PartMeter { stage, level, voices };
            }
            let (reads, take) = (fields.u8()?, fields.u8()?);
            if (reads | take) & !CHANNEL_MASK_ALL != 0 {
                return Err(ProtocolError::BadValue("channel mask"));
            }
            block.masks = ChannelMasks { reads, take };
            FromInstruments::Block(block)
        }
        other => return Err(ProtocolError::UnknownKind(other)),
    };
    fields.end()?;
    Ok(message)
}

/// One frame whose payload is at most `max` bytes, held to it before
/// anything is allocated; `None` at a clean end.
fn read_bounded(input: &mut dyn Read, max: usize) -> Result<Option<(u8, Vec<u8>)>, ProtocolError> {
    let mut header = [0_u8; HEADER_BYTES];
    match input.read_exact(&mut header) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let [kind, length @ ..] = header;
    let length = usize::try_from(u32::from_be_bytes(length)).map_err(|_| ProtocolError::TooLong(usize::MAX))?;
    if length > max {
        return Err(ProtocolError::TooLong(length));
    }
    let mut payload = Vec::with_capacity(length);
    input.take(u64::try_from(length).map_err(|_| ProtocolError::TooLong(length))?).read_to_end(&mut payload)?;
    if payload.len() != length {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
    }
    Ok(Some((kind, payload)))
}
