//! Sound on the pipes (`architecture.md` section 6.4, the engine's area AUD):
//! the voice operations a decoder's audio receiver produces, carried to the
//! trusted core and on to the interface, tagged with their channel, which
//! mixes and plays them. One payload form serves both pipes; the
//! first byte names the operation, and each side accepts only the
//! operations meant for it.

use neoteletext_audio::record::{synth8_KEYS_DUAL, synth8_KEYS_SPLIT, synth8_KEYS_WHOLE};
use neoteletext_audio::{CHANNELS, Codec, DUCK_PERCENT, MAX_FADE_MS, MAX_GAIN, MIN_FADE_MS, MOST_BANK_BYTES, MOST_BANKS, MOST_EVENT_BLOCK_BYTES, SAMPLE_RATES};
use neoteletext_rules::limits::{MAX_MIDI_DATA, MAX_PART, MAX_VARIANT, MAX_WATCHED};
use neoteletext_rules::table::{WATCH_ENVELOPE_LEVEL, WATCH_ENVELOPE_STAGE, WATCH_LEVEL, WATCH_VOICES};

use super::{Fields, ProtocolError};

#[cfg(test)]
mod tests;

/// One channel's share of what the sound helper holds: 32 MB of 16-bit
/// PCM (REQ-5524), as a sound's length is counted.
const CHANNEL_SHARE_SAMPLES: u32 = 16 * 1024 * 1024;

/// The longest sound the browser plays: one channel's whole share
/// ([`MAX_HELD_SAMPLES`]), 349 seconds at the highest rate. No length cap
/// of its own: DEC-7904 item 14 drops the two-minute cap, since what a
/// sound holds is bounded by the share (script-api.md section 10.6,
/// `MAX_SOUND_SAMPLES`; gap M8).
pub const MAX_SOUND_SAMPLES: u32 = CHANNEL_SHARE_SAMPLES;

/// The most samples of sound the sound helper holds for one channel: 32 MB
/// of 16-bit PCM (REQ-5524). The trusted core's ledger charges every sound
/// and stream a channel's decoder names against it (`core`'s `hearing.rs`);
/// the sound helper counts again what its mixer holds, with the sounds let
/// go of that a voice still plays out, which the core cannot see
/// (TODO-7650 B5). DEC-7904 item 14 keeps this per-identity figure and
/// sizes only the total from memory.
pub const MAX_HELD_SAMPLES: u64 = CHANNEL_SHARE_SAMPLES as u64;
const _: () = assert!(MAX_SOUND_SAMPLES as u64 == MAX_HELD_SAMPLES, "the longest sound is one channel's whole share");

/// The highest rate a sound has (the engine's `SAMPLE_RATES`), which is
/// the rate the sound helper mixes at: a second of any sound holds at most
/// this many samples.
pub const HIGHEST_RATE_HZ: u32 = {
    let mut rates: &[u32] = &SAMPLE_RATES;
    let mut highest = 0;
    while let [rate, rest @ ..] = rates {
        if *rate > highest {
            highest = *rate;
        }
        rates = rest;
    }
    highest
};

/// The least the sound helper holds for every channel together, whatever
/// the machine: two channels' worth, REQ-5524's figure before the total
/// was sized from memory (DEC-7904 item 14 never lowers a bound that
/// music already had).
pub const LEAST_TOTAL_HELD_SAMPLES: u64 = 2 * MAX_HELD_SAMPLES;
/// The most it holds for every channel together: every tab's channel at
/// its whole share, past which the total bounds nothing the shares do not.
pub const MOST_TOTAL_HELD_SAMPLES: u64 = crate::MAX_TABS as u64 * MAX_HELD_SAMPLES;
const _: () = assert!(LEAST_TOTAL_HELD_SAMPLES <= MOST_TOTAL_HELD_SAMPLES);
/// The share of the machine's physical memory the sound helper's held
/// samples of every tab may take together: one eighth. Decoded sound is the
/// sound helper's whole working set, beside one decoder and one script host
/// a tab (bounded at 512 MiB and 128 MiB, confine's role limits) and the
/// interface; an eighth leaves the rest to them and to the system, and
/// holds 512 MiB on a machine of 4 GiB, sixteen channels' worth, and the
/// least ([`LEAST_TOTAL_HELD_SAMPLES`]) on one of 512 MiB or less
/// (DEC-7904 item 14, gap M8).
pub const HELD_MEMORY_SHARE_DIVISOR: u64 = 8;
/// Bytes of one held sample: 16-bit PCM.
const BYTES_PER_HELD_SAMPLE: u64 = size_of::<i16>() as u64;

/// The most samples of sound the sound helper holds for every channel
/// together on a machine of `physical_memory_bytes` (REQ-5524, DEC-7904
/// item 14): [`HELD_MEMORY_SHARE_DIVISOR`]'s share of it, never below
/// [`LEAST_TOTAL_HELD_SAMPLES`] nor above [`MOST_TOTAL_HELD_SAMPLES`]; the
/// least where the machine does not say. The trusted core measures the
/// memory once and gives the figure to its ledger and to the sound helper
/// (`sound::ToSound::TotalHeld`), so both refuse at the same figure.
#[must_use]
pub fn total_held_samples(physical_memory_bytes: Option<u64>) -> u64 {
    physical_memory_bytes.map_or(LEAST_TOTAL_HELD_SAMPLES, |bytes| {
        (bytes / HELD_MEMORY_SHARE_DIVISOR / BYTES_PER_HELD_SAMPLE).clamp(LEAST_TOTAL_HELD_SAMPLES, MOST_TOTAL_HELD_SAMPLES)
    })
}
/// The most samples in one message: 64 KB of 16-bit samples.
pub const MAX_MESSAGE_SAMPLES: usize = 32 * 1024;

const OP_DEFINE: u8 = 1;
const OP_SAMPLES: u8 = 2;
const OP_FORGET: u8 = 3;
const OP_START: u8 = 4;
const OP_STOP: u8 = 5;
const OP_GAIN: u8 = 6;
/// The trusted core's alone: the interface forgets every sound of a channel.
const OP_RESET: u8 = 7;
const OP_STREAM: u8 = 8;
const OP_STREAM_SAMPLES: u8 = 9;
/// The trusted core's alone: the user muted or unmuted a channel.
const OP_MUTE: u8 = 10;
/// A stream ends (the engine's INT-36): a dedicated operation rather than
/// a channel on [`Audio::Forget`], which ends every stream of a sound.
const OP_END_STREAM: u8 = 11;

/// One bank of the local sound about to start (page-rules.md RULE-63).
const OP_LOCAL_BANK: u8 = 12;
/// A local sound starts: its instrument is made in the sound helper.
const OP_LOCAL: u8 = 13;
/// One MIDI message of a rule's `midi` action, for a local sound.
const OP_LOCAL_MIDI: u8 = 14;
/// The trusted core's alone: the watch list of a view (RULE-33 item 2).
const OP_WATCH: u8 = 15;
/// A cue mark of a sound playing (page-rules.md RULE-63, RULE-109), from a
/// decoder. Operation 17, the pause of a hidden view's local sounds, was
/// withdrawn: a hidden tab keeps sounding (DEC-7746 item 2, TODO-7757
/// step 2), and the number is not reused.
const OP_CUE: u8 = 16;
/// One system exclusive message for a local sound (RULE-63's
/// `LocalSystemExclusive`; script-api.md section 3.5.11, N2).
const OP_LOCAL_SYSTEM_EXCLUSIVE: u8 = 18;
/// One device of an audio channel ends, the channel and its other devices
/// playing on (script-api.md section 3.5.2, several devices on one
/// channel, DEC-7904 item 6).
const OP_LOCAL_END: u8 = 19;
/// A device's messages scheduled and not yet due are dropped (operation
/// 25, `SOUND_CLEAR`, DEC-7904).
const OP_LOCAL_CLEAR: u8 = 20;
/// The decoder's alone: a step's timed operations follow, each placed at
/// its `at` after the sound helper's audio time when this arrives
/// (script-api.md section 3.5.13, gap M2: "the sound helper anchors each
/// step's batch to its own audio time").
const OP_ANCHOR: u8 = 21;
/// The most bytes of a local sound's system exclusive message after its
/// `0xF0`: the largest message any family's interface defines
/// (script-api.md section 10.6, `MOST_MESSAGE_BYTES`, DEC-7904 item 13),
/// synth7's 32-voice dump. Each family's own bound is its document's, and
/// the family's `interface::accepts` holds it there.
pub const MAX_LOCAL_SYSTEM_EXCLUSIVE: usize = MOST_MESSAGE_BYTES;
/// synth7's 32-voice bulk dump as a file holds it, from its `0xF0` to its
/// `0xF7` (synth7.md S7-41): six bytes of header, 32 packed voices of 128
/// bytes, a checksum and the end. The largest message of any family
/// (script-api.md section 10.6); the bytes after the `0xF0` are one fewer.
pub const MOST_MESSAGE_BYTES: usize = BANK_HEADER_BYTES + BANK_VOICES * PACKED_VOICE_BYTES + BANK_TRAILER_BYTES;
/// S7-41: `F0 43 0n 09 20 00`.
const BANK_HEADER_BYTES: usize = 6;
/// S7-41: the voices of a synth7 bank.
const BANK_VOICES: usize = 32;
/// S7-41: one voice packed.
const PACKED_VOICE_BYTES: usize = 128;
/// S7-41: the checksum and `F7`.
const BANK_TRAILER_BYTES: usize = 2;
const _: () = assert!(MOST_MESSAGE_BYTES == 4_104);
/// Every other family's largest message (script-api.md section 10.6):
/// the engine's `midi::MOST_SYSTEM_EXCLUSIVE_BYTES`.
pub const MOST_OTHER_MESSAGE_BYTES: usize = 256;

/// The scheduling horizon (script-api.md sections 3.5.3 and 10.6,
/// `SCHEDULE_HORIZON_MS`, DEC-7904 item 14): a message takes effect at
/// most one second after the step that sent it, so that it outlasts the
/// script's worst stall and a hidden tab's throttled timers. Starred in
/// the specification until the cost of the time-ordered queue on the
/// real-time path is measured (gap M2).
pub const SCHEDULE_HORIZON_MS: u16 = 1_000;
/// The wire's resolution of a time offset: tenths of a millisecond
/// (midi-architecture.md MIDI-5, MIDI-17).
pub const AT_UNITS_PER_MS: u16 = 10;
/// The largest time offset, in tenths of a millisecond.
pub const MOST_AT: u16 = SCHEDULE_HORIZON_MS * AT_UNITS_PER_MS;
/// The bytes of one view's messages scheduled and not yet due that the
/// sound helper holds (script-api.md section 10.6, `MOST_SCHEDULED_BYTES`,
/// DEC-7904 item 14), replacing the count `MAX_QUEUED_MIDI`. Past it the
/// sound helper drops and counts, and the script is told by event 25.
pub const MOST_SCHEDULED_BYTES: usize = 1_048_576;
/// The horizon in ticks of the 60-tick clock.
const HORIZON_TICKS: usize = SCHEDULE_HORIZON_MS as usize * 60 / 1_000;
/// The bytes of the largest channel voice message: status and two data
/// bytes.
const LARGEST_CHANNEL_MESSAGE_BYTES: usize = 3;
// Section 10.6: sized to hold at least a whole horizon of a page's sound
// commands, so that a page within its rate never fills it.
const _: () = assert!(MOST_SCHEDULED_BYTES >= crate::rules::SOUND_COMMAND_BUDGET as usize * HORIZON_TICKS * LARGEST_CHANNEL_MESSAGE_BYTES);

/// The most bytes of a bank image a local sound is given: the audio
/// profile's (`neoteletext_audio::MOST_BANK_BYTES`, MIDI-55).
pub const MAX_BANK_IMAGE: usize = MOST_BANK_BYTES as usize;
/// The most bytes of a local sound's setup block: one event block of the
/// audio profile (`neoteletext_audio::MOST_EVENT_BLOCK_BYTES`, MIDI-30).
pub const MAX_LOCAL_SETUP: usize = MOST_EVENT_BLOCK_BYTES;
/// The octave bands of a channel's `"bands"` (script-api.md section 3.5.8;
/// DEC-8300 item 7): the engine mixer's `SPECTRUM_BANDS`, asserted equal
/// in the sound helper, which meters them.
pub const SPECTRUM_BANDS: usize = 10;
/// A slot's kind beside the rule table's four: one octave band of an
/// audio channel's level, its part the band, 0 the lowest (DEC-8301 item
/// 3). No rule table names it (it is the script API's own value), so it
/// is not among the table's `WATCH_` kinds.
pub const WATCH_BANDS: u8 = 5;
const _: () = assert!(WATCH_BANDS != WATCH_LEVEL && WATCH_BANDS != WATCH_ENVELOPE_STAGE && WATCH_BANDS != WATCH_ENVELOPE_LEVEL && WATCH_BANDS != WATCH_VOICES);
/// The most slots of a watch list, and so the most bytes of a metered
/// report: the rule table's `MAX_WATCHED` (RULE-33) of the table's and
/// the scripts' values, beside which the scripts' `"bands"` take one slot
/// for each band of each audio channel watched, each once however many
/// watches read it (DEC-8300 item 7: a `"bands"` watch counts as one
/// against `MAX_WATCHED`, though it is ten values).
pub const MAX_WATCH_SLOTS: usize = MAX_WATCHED + neoteletext_rules::limits::AUDIO_CHANNELS * SPECTRUM_BANDS;
// A count of slots is carried in one byte.
const _: () = assert!(MAX_WATCH_SLOTS <= u8::MAX as usize);
/// The MIDI status bytes a rule's `midi` action and a script carry
/// (RULE-21 as amended on 6 December 2026, DEC-7904 item 8): note off,
/// note on, polyphonic key pressure, control change, program change,
/// channel pressure and pitch bend, by their high four bits (MIDI 1.0
/// Detailed Specification, "Channel Voice Messages"): every channel voice
/// message.
pub const MIDI_STATUS_KINDS: [u8; 7] = [0x80, 0x90, 0xA0, 0xB0, 0xC0, 0xD0, 0xE0];
/// The bits of a status byte that name its kind; the rest are its MIDI
/// channel.
pub const MIDI_KIND_MASK: u8 = 0xF0;
/// Channel pressure's kind: its one data byte is the first, and the second
/// is carried as 0 (script-api.md section 10.2, operation 33).
const CHANNEL_PRESSURE: u8 = 0xD0;
/// The system real-time messages a script's device takes, each carried
/// as a status with both data bytes 0: the timing clock, start, continue
/// and stop, which synth8's and synth60's arpeggiators follow (MIDI 1.0
/// Detailed Specification, Table VI; neoteletext-common's
/// midi-architecture.md MIDI-8 and MIDI-23 as amended, TODO-7932). The
/// engine's `midi::block::carried_real_time` takes the same four, which
/// the script host asserts. A rule's `midi` action never carries one
/// (RULE-21): only a script's device, never device 0, is given one.
pub const REAL_TIME_STATUSES: [u8; 4] = [0xF8, 0xFA, 0xFB, 0xFC];

/// Whether `status` is one of [`REAL_TIME_STATUSES`].
#[must_use]
pub fn is_real_time(status: u8) -> bool {
    REAL_TIME_STATUSES.contains(&status)
}

const FLAG_LOOP: u8 = 1;
const FLAG_AFTER_CURRENT: u8 = 2;
const ALL_FLAGS: u8 = FLAG_LOOP | FLAG_AFTER_CURRENT;

/// A sound: the audio receiver's handle and generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Sound {
    /// The OBJECT record's handle.
    pub handle: u8,
    /// Its generation.
    pub generation: u16,
}

/// The device a slot of a rule table reads, and the one a script's watch
/// of a channel reads: the channel's own, or its first device started
/// (`script-api.md` section 3.5.2; gap M3). A script's device is its local
/// id, never 0.
pub use neoteletext_rules::table::CHANNEL_DEVICE;

/// One metered value a view's table or scripts read (RULE-33 item 1): a
/// slot of the watch list, and one byte of each metered report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatchSlot {
    /// The audio channel, 0 to 3.
    pub channel: u8,
    /// The device on the channel whose envelope or voices are metered
    /// (`script-api.md` section 3.5.8; gap M3, DEC-7933 item 12 withdrawn):
    /// [`CHANNEL_DEVICE`], or a script's local id, so that two devices of
    /// one family and part sharing a channel are metered apart. A level is
    /// the audio channel's, and its slot names [`CHANNEL_DEVICE`].
    pub device: u16,
    /// 1 `level`, 2 `envelope_stage`, 3 `envelope_level`, 4 `voices`,
    /// [`WATCH_BANDS`] one octave band of the channel's level.
    pub kind: u8,
    /// The part, 0 to 15; 0 for a level; the band, 0 the lowest, for
    /// [`WATCH_BANDS`].
    pub part: u8,
}

/// A local sound's start (RULE-60, RULE-63; the engine's
/// `neoteletext_audio::port::LocalStart`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalStart {
    /// The sound.
    pub sound: Sound,
    /// The family: the synth6581 family's code 12 (REQ-7837), a family
    /// that plays notes, 13 to 18, 20 or 21, or an effect's, 22 to 24
    /// (effects.md section 4).
    pub family: u8,
    /// The variant of the family, 0 to 2.
    pub variant: u8,
    /// The family's option byte: synth8's key mode, the synth6581
    /// family's clock, else 0.
    pub option: u8,
    /// synth8's split point, a MIDI key; 0 for every other family.
    pub split: u8,
    /// 0 to 100 per cent.
    pub gain: u8,
    /// 5 to 10 000 milliseconds.
    pub fade_ms: u16,
    /// The other channels' level while this plays: a Table 19 step.
    pub duck_percent: u8,
    /// The setup block, at most [`MAX_LOCAL_SETUP`] bytes: an event list
    /// the sound helper applies to the new instrument. Passed on unread by
    /// the trusted core.
    pub setup: Vec<u8>,
}

/// One voice operation (the engine's REQ-AUD-018).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Audio {
    /// A sound exists: make room for it, silent until its samples arrive.
    Define {
        /// The sound.
        sound: Sound,
        /// One of the profile's sample rates.
        rate_hz: u32,
        /// Its length, at most [`MAX_SOUND_SAMPLES`].
        samples: u32,
    },
    /// Samples of a sound from sample `first`.
    Samples {
        /// The sound.
        sound: Sound,
        /// Where they start.
        first: u32,
        /// At most [`MAX_MESSAGE_SAMPLES`], ending within the sound's bound.
        pcm: Vec<i16>,
    },
    /// The sound is gone; a voice already playing it plays to its end, and
    /// every stream of it, on any audio channel, ends as
    /// [`Audio::EndStream`] ends one.
    Forget(Sound),
    /// Start a sound on a channel.
    Start {
        /// 0 to 3.
        channel: u8,
        /// The sound.
        sound: Sound,
        /// 0 to 100 per cent.
        gain: u8,
        /// 5 to 10 000 milliseconds.
        fade_ms: u16,
        /// Repeat until stopped.
        looped: bool,
        /// The other channels' level while this plays: a Table 19 step.
        duck_percent: u8,
        /// Wait for the channel's current sound to end.
        after_current: bool,
        /// When it takes effect after the step's anchor ([`Audio::Anchor`]),
        /// in tenths of a millisecond, 0 to [`MOST_AT`]; 0 for a rule's or
        /// the server's, which take effect as they arrive.
        at: u16,
    },
    /// Ramp a channel to silence and stop it, every device on it with it,
    /// dropping what they have scheduled.
    Stop {
        /// 0 to 3.
        channel: u8,
        /// 5 to 10 000 milliseconds.
        fade_ms: u16,
        /// As [`Audio::Start`]'s.
        at: u16,
    },
    /// Ramp a channel to a new gain.
    Gain {
        /// 0 to 3.
        channel: u8,
        /// 0 to 100 per cent.
        gain: u8,
        /// 5 to 10 000 milliseconds.
        fade_ms: u16,
        /// As [`Audio::Start`]'s.
        at: u16,
    },
    /// A stream begins on an audio channel (the engine's REQ-AUD-014,
    /// INT-33 and INT-37): samples of the sound follow in order, with no
    /// length known ahead, until [`Audio::EndStream`] or [`Audio::Forget`].
    /// A stream is named by its audio channel and its sound together, so
    /// one sound may stream on two audio channels at once, each its own
    /// playing; a stream begun under a name still held replaces it.
    Stream {
        /// 0 to 3.
        channel: u8,
        /// The sound.
        sound: Sound,
        /// One of the profile's sample rates.
        rate_hz: u32,
    },
    /// The next samples of the stream of a sound on an audio channel.
    StreamSamples {
        /// 0 to 3.
        channel: u8,
        /// The sound.
        sound: Sound,
        /// At most [`MAX_MESSAGE_SAMPLES`].
        pcm: Vec<i16>,
    },
    /// The stream of a sound on an audio channel ends (the engine's
    /// INT-36): no more samples come. Its voice plays what it holds, then
    /// ends, and a sound queued after it on that channel starts.
    EndStream {
        /// 0 to 3.
        channel: u8,
        /// The sound.
        sound: Sound,
    },
    /// One bank of the local sound about to start on an audio channel
    /// (RULE-63 operation 12): the banks of a start come in index order,
    /// each before its [`Audio::Local`]. The image is passed on unread by
    /// the trusted core.
    LocalBank {
        /// 0 to 3.
        channel: u8,
        /// The sound.
        sound: Sound,
        /// The bank's index, 0 to 9.
        index: u8,
        /// The bank image, at most [`MAX_BANK_IMAGE`] bytes.
        image: Vec<u8>,
    },
    /// A local sound starts on an audio channel (RULE-63 operation 13):
    /// the sound helper makes the family's instrument with the banks given
    /// for that channel and sound since the last start, and applies the
    /// setup. Device 0 is the channel's own local sound, the one a page's
    /// rules and the server's records reach and a start replaces; any
    /// other device is a script's, by its local id, summed with the rest
    /// of the channel (script-api.md section 3.5.2, DEC-7904 item 6).
    Local {
        /// 0 to 3.
        channel: u8,
        /// The device: 0, or a script's local id.
        device: u16,
        /// As [`Audio::Start`]'s.
        at: u16,
        /// The start.
        start: LocalStart,
    },
    /// One MIDI channel voice message for a device of an audio channel:
    /// a rule's `midi` action's (RULE-21, RULE-63 operation 14), always
    /// to device 0 at 0, or a script's.
    LocalMidi {
        /// 0 to 3.
        channel: u8,
        /// The device: 0, or a script's local id.
        device: u16,
        /// As [`Audio::Start`]'s.
        at: u16,
        /// Any channel voice message ([`MIDI_STATUS_KINDS`]), with the
        /// part's MIDI channel in its low four bits; to a script's device
        /// also one of [`REAL_TIME_STATUSES`], its data bytes 0.
        status: u8,
        /// 0 to 127.
        data1: u8,
        /// 0 to 127; 0 for channel pressure.
        data2: u8,
    },
    /// One system exclusive message for a device of an audio channel,
    /// from a script (RULE-63's `LocalSystemExclusive`; DEC-7871 item 4
    /// chose a message of its own over a widened [`Audio::LocalMidi`],
    /// which stays a channel voice message, RULE-21).
    LocalSystemExclusive {
        /// 0 to 3.
        channel: u8,
        /// The device: 0, or a script's local id.
        device: u16,
        /// As [`Audio::Start`]'s.
        at: u16,
        /// The bytes after the `0xF0`: one whole message by the engine's
        /// rule, at most [`MAX_LOCAL_SYSTEM_EXCLUSIVE`].
        bytes: Vec<u8>,
    },
    /// One device of an audio channel ends, its notes released and what
    /// it scheduled after `at` dropped; the channel's other devices play
    /// on (script-api.md section 3.5.2).
    LocalEnd {
        /// 0 to 3.
        channel: u8,
        /// The device: 0, or a script's local id.
        device: u16,
        /// 5 to 10 000 milliseconds.
        fade_ms: u16,
        /// As [`Audio::Start`]'s.
        at: u16,
    },
    /// A device's messages scheduled and not yet due are dropped, at once
    /// (operation 25, `SOUND_CLEAR`).
    LocalClear {
        /// 0 to 3.
        channel: u8,
        /// The device: 0, or a script's local id.
        device: u16,
    },
    /// A step's timed operations follow, each placed
    /// at its `at` after the sound helper's audio time when this arrives,
    /// until the next anchor (script-api.md section 3.5.13, gap M2).
    Anchor,
    /// The watch list of the channel's view (RULE-33 item 2, RULE-63
    /// operation 15), replacing the one before: at most
    /// [`MAX_WATCH_SLOTS`] slots; empty for none. Only the trusted core
    /// sends it.
    Watch(Vec<WatchSlot>),
    /// A cue point of the sound streaming on an audio channel (RULE-109,
    /// RULE-63): the sound helper reports it heard when the device buffer
    /// holding sample `position` of the stream has been rendered.
    Cue {
        /// 0 to 3.
        channel: u8,
        /// The sound.
        sound: Sound,
        /// Samples from the stream's first sample.
        position: u64,
        /// The cue's number, 0 to `MAX_CUE`.
        number: u8,
    },
    /// Forget every sound of the channel and stop its voices at once: its
    /// decoder ended. Only the trusted core sends it.
    Reset,
    /// The user muted the channel's tab, or unmuted it. Only the trusted
    /// core sends it.
    Mute(bool),
}

/// Who sends a payload, which decides what it may carry.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sender {
    Decoder,
    Core,
}

fn push_sound(payload: &mut Vec<u8>, sound: Sound) {
    payload.push(sound.handle);
    payload.extend_from_slice(&sound.generation.to_be_bytes());
}

/// The payload of `audio`, checked against the same bounds the reader
/// applies, so a faulty sender is caught at once.
#[expect(clippy::too_many_lines, reason = "one arm for each voice operation, beside its reader's")]
pub(crate) fn push(payload: &mut Vec<u8>, audio: &Audio, sender: Sender) -> Result<(), ProtocolError> {
    match audio {
        Audio::Define { sound, rate_hz, samples } => {
            payload.push(OP_DEFINE);
            push_sound(payload, *sound);
            payload.extend_from_slice(&rate_hz.to_be_bytes());
            payload.extend_from_slice(&samples.to_be_bytes());
        }
        Audio::Samples { sound, first, pcm } => {
            payload.push(OP_SAMPLES);
            push_sound(payload, *sound);
            payload.extend_from_slice(&first.to_be_bytes());
            for sample in pcm {
                payload.extend_from_slice(&sample.to_le_bytes());
            }
        }
        Audio::Forget(sound) => {
            payload.push(OP_FORGET);
            push_sound(payload, *sound);
        }
        Audio::Start { channel, sound, gain, fade_ms, looped, duck_percent, after_current, at } => {
            payload.extend_from_slice(&[OP_START, *channel]);
            push_sound(payload, *sound);
            payload.push(*gain);
            payload.extend_from_slice(&fade_ms.to_be_bytes());
            payload.push(*duck_percent);
            payload.push(if *looped { FLAG_LOOP } else { 0 } | if *after_current { FLAG_AFTER_CURRENT } else { 0 });
            payload.extend_from_slice(&at.to_be_bytes());
        }
        Audio::Stop { channel, fade_ms, at } => {
            payload.extend_from_slice(&[OP_STOP, *channel]);
            payload.extend_from_slice(&fade_ms.to_be_bytes());
            payload.extend_from_slice(&at.to_be_bytes());
        }
        Audio::Gain { channel, gain, fade_ms, at } => {
            payload.extend_from_slice(&[OP_GAIN, *channel, *gain]);
            payload.extend_from_slice(&fade_ms.to_be_bytes());
            payload.extend_from_slice(&at.to_be_bytes());
        }
        Audio::Stream { channel, sound, rate_hz } => {
            payload.extend_from_slice(&[OP_STREAM, *channel]);
            push_sound(payload, *sound);
            payload.extend_from_slice(&rate_hz.to_be_bytes());
        }
        Audio::StreamSamples { channel, sound, pcm } => {
            payload.extend_from_slice(&[OP_STREAM_SAMPLES, *channel]);
            push_sound(payload, *sound);
            for sample in pcm {
                payload.extend_from_slice(&sample.to_le_bytes());
            }
        }
        Audio::EndStream { channel, sound } => {
            payload.extend_from_slice(&[OP_END_STREAM, *channel]);
            push_sound(payload, *sound);
        }
        Audio::LocalBank { channel, sound, index, image } => {
            payload.extend_from_slice(&[OP_LOCAL_BANK, *channel]);
            push_sound(payload, *sound);
            payload.push(*index);
            payload.extend_from_slice(image);
        }
        Audio::Local { channel, device, at, start } => {
            payload.extend_from_slice(&[OP_LOCAL, *channel]);
            payload.extend_from_slice(&device.to_be_bytes());
            payload.extend_from_slice(&at.to_be_bytes());
            push_sound(payload, start.sound);
            payload.extend_from_slice(&[start.family, start.variant, start.option, start.split, start.gain]);
            payload.extend_from_slice(&start.fade_ms.to_be_bytes());
            payload.push(start.duck_percent);
            payload.extend_from_slice(&start.setup);
        }
        Audio::LocalMidi { channel, device, at, status, data1, data2 } => {
            payload.extend_from_slice(&[OP_LOCAL_MIDI, *channel]);
            payload.extend_from_slice(&device.to_be_bytes());
            payload.extend_from_slice(&at.to_be_bytes());
            payload.extend_from_slice(&[*status, *data1, *data2]);
        }
        Audio::LocalSystemExclusive { channel, device, at, bytes } => {
            if !crate::script::batch::whole_system_exclusive(bytes) {
                return Err(ProtocolError::BadValue("local system exclusive"));
            }
            payload.extend_from_slice(&[OP_LOCAL_SYSTEM_EXCLUSIVE, *channel]);
            payload.extend_from_slice(&device.to_be_bytes());
            payload.extend_from_slice(&at.to_be_bytes());
            payload.extend_from_slice(bytes);
        }
        Audio::LocalEnd { channel, device, fade_ms, at } => {
            payload.extend_from_slice(&[OP_LOCAL_END, *channel]);
            payload.extend_from_slice(&device.to_be_bytes());
            payload.extend_from_slice(&fade_ms.to_be_bytes());
            payload.extend_from_slice(&at.to_be_bytes());
        }
        Audio::LocalClear { channel, device } => {
            payload.extend_from_slice(&[OP_LOCAL_CLEAR, *channel]);
            payload.extend_from_slice(&device.to_be_bytes());
        }
        Audio::Anchor => payload.push(OP_ANCHOR),
        Audio::Watch(slots) => {
            payload.push(OP_WATCH);
            crate::push_count_u8(payload, slots.len(), MAX_WATCH_SLOTS, "watch list")?;
            for slot in slots {
                push_watch_slot(payload, *slot);
            }
        }
        Audio::Cue { channel, sound, position, number } => {
            payload.extend_from_slice(&[OP_CUE, *channel]);
            push_sound(payload, *sound);
            payload.extend_from_slice(&position.to_be_bytes());
            payload.push(*number);
        }
        Audio::Reset => payload.push(OP_RESET),
        Audio::Mute(muted) => payload.extend_from_slice(&[OP_MUTE, u8::from(*muted)]),
    }
    // What would be refused on arrival is refused on sending.
    read(&mut Fields::new(payload), sender).map(|_| ())
}

/// Reads an audio payload from `sender`, checking every bound.
pub(crate) fn read(fields: &mut Fields<'_>, sender: Sender) -> Result<Audio, ProtocolError> {
    let operation = fields.u8()?;
    let audio = match operation {
        OP_DEFINE => {
            let sound = sound(fields)?;
            let rate_hz = rate(fields)?;
            let samples = fields.u32()?;
            if samples == 0 || samples > MAX_SOUND_SAMPLES {
                return Err(ProtocolError::BadValue("sound length"));
            }
            Audio::Define { sound, rate_hz, samples }
        }
        OP_SAMPLES => {
            let sound = sound(fields)?;
            let first = fields.u32()?;
            let bytes = fields.take(fields.remaining())?;
            let (pairs, odd) = bytes.as_chunks::<2>();
            if !odd.is_empty() || pairs.is_empty() || pairs.len() > MAX_MESSAGE_SAMPLES {
                return Err(ProtocolError::BadValue("samples"));
            }
            let end = u32::try_from(pairs.len()).ok().and_then(|count| first.checked_add(count));
            if end.is_none_or(|end| end > MAX_SOUND_SAMPLES) {
                return Err(ProtocolError::BadValue("samples beyond the sound"));
            }
            Audio::Samples { sound, first, pcm: pairs.iter().map(|pair| i16::from_le_bytes(*pair)).collect() }
        }
        OP_FORGET => Audio::Forget(sound(fields)?),
        OP_START => {
            let channel = channel(fields)?;
            let sound = sound(fields)?;
            let gain = gain(fields)?;
            let fade_ms = fade(fields)?;
            let duck_percent = fields.u8()?;
            if !DUCK_PERCENT.contains(&duck_percent) {
                return Err(ProtocolError::BadValue("duck"));
            }
            let flags = fields.u8()?;
            if flags & !ALL_FLAGS != 0 {
                return Err(ProtocolError::BadValue("audio flags"));
            }
            let at = at(fields)?;
            Audio::Start { channel, sound, gain, fade_ms, looped: flags & FLAG_LOOP != 0, duck_percent, after_current: flags & FLAG_AFTER_CURRENT != 0, at }
        }
        OP_STOP => Audio::Stop { channel: channel(fields)?, fade_ms: fade(fields)?, at: at(fields)? },
        OP_GAIN => Audio::Gain { channel: channel(fields)?, gain: gain(fields)?, fade_ms: fade(fields)?, at: at(fields)? },
        OP_STREAM => Audio::Stream { channel: channel(fields)?, sound: sound(fields)?, rate_hz: rate(fields)? },
        OP_STREAM_SAMPLES => {
            let channel = channel(fields)?;
            let sound = sound(fields)?;
            let bytes = fields.take(fields.remaining())?;
            let (pairs, odd) = bytes.as_chunks::<2>();
            if !odd.is_empty() || pairs.is_empty() || pairs.len() > MAX_MESSAGE_SAMPLES {
                return Err(ProtocolError::BadValue("samples"));
            }
            Audio::StreamSamples { channel, sound, pcm: pairs.iter().map(|pair| i16::from_le_bytes(*pair)).collect() }
        }
        OP_END_STREAM => Audio::EndStream { channel: channel(fields)?, sound: sound(fields)? },
        OP_LOCAL_BANK | OP_LOCAL | OP_LOCAL_MIDI => read_local(operation, fields)?,
        OP_LOCAL_SYSTEM_EXCLUSIVE => {
            let channel = channel(fields)?;
            let device = fields.u16()?;
            let at = at(fields)?;
            let length = fields.remaining();
            let bytes = fields.take(length)?;
            if !crate::script::batch::whole_system_exclusive(bytes) {
                return Err(ProtocolError::BadValue("local system exclusive"));
            }
            Audio::LocalSystemExclusive { channel, device, at, bytes: bytes.to_vec() }
        }
        OP_LOCAL_END => Audio::LocalEnd { channel: channel(fields)?, device: fields.u16()?, fade_ms: fade(fields)?, at: at(fields)? },
        OP_LOCAL_CLEAR => Audio::LocalClear { channel: channel(fields)?, device: fields.u16()? },
        OP_ANCHOR => Audio::Anchor,
        OP_WATCH if sender == Sender::Core => {
            let count = fields.count_u8(MAX_WATCH_SLOTS, "watch list")?;
            let mut slots = Vec::with_capacity(count);
            for _ in 0..count {
                slots.push(watch_slot(fields)?);
            }
            Audio::Watch(slots)
        }
        OP_CUE => {
            let channel = channel(fields)?;
            let sound = sound(fields)?;
            let position = u64::from_be_bytes(fields.array()?);
            let number = fields.u8()?;
            if number > neoteletext_rules::limits::MAX_CUE {
                return Err(ProtocolError::BadValue("cue number"));
            }
            Audio::Cue { channel, sound, position, number }
        }
        OP_RESET if sender == Sender::Core => Audio::Reset,
        OP_MUTE if sender == Sender::Core => Audio::Mute(fields.flag("mute")?),
        _ => return Err(ProtocolError::BadValue("audio operation")),
    };
    fields.end()?;
    Ok(audio)
}

/// Reads a local sound's operation (page-rules.md RULE-63), each field
/// within its bound: the bank image and the setup block are bounded in
/// length and otherwise unread.
fn read_local(operation: u8, fields: &mut Fields<'_>) -> Result<Audio, ProtocolError> {
    Ok(match operation {
        OP_LOCAL_BANK => {
            let channel = channel(fields)?;
            let sound = sound(fields)?;
            let index = fields.u8()?;
            if usize::from(index) >= MOST_BANKS {
                return Err(ProtocolError::BadValue("bank index"));
            }
            let length = fields.remaining();
            if length == 0 || length > MAX_BANK_IMAGE {
                return Err(ProtocolError::BadValue("bank image"));
            }
            Audio::LocalBank { channel, sound, index, image: fields.take(length)?.to_vec() }
        }
        OP_LOCAL => {
            let channel = channel(fields)?;
            let (device, at) = (fields.u16()?, at(fields)?);
            let sound = sound(fields)?;
            let (family, variant, option, split) = (fields.u8()?, fields.u8()?, fields.u8()?, fields.u8()?);
            check_instrument(family, variant, option, split)?;
            let gain = gain(fields)?;
            let fade_ms = fade(fields)?;
            let duck_percent = fields.u8()?;
            if !DUCK_PERCENT.contains(&duck_percent) {
                return Err(ProtocolError::BadValue("duck"));
            }
            let length = fields.remaining();
            if length > MAX_LOCAL_SETUP {
                return Err(ProtocolError::BadValue("local setup"));
            }
            Audio::Local {
                channel,
                device,
                at,
                start: LocalStart { sound, family, variant, option, split, gain, fade_ms, duck_percent, setup: fields.take(length)?.to_vec() },
            }
        }
        _ => {
            let channel = channel(fields)?;
            let (device, at) = (fields.u16()?, at(fields)?);
            let (status, data1, data2) = (fields.u8()?, fields.u8()?, fields.u8()?);
            // Device 0 is the channel's own, which rules reach: RULE-21's
            // channel voice messages alone.
            if device == 0 { check_midi(status, data1, data2) } else { check_device_midi(status, data1, data2) }?;
            Audio::LocalMidi { channel, device, at, status, data1, data2 }
        }
    })
}

/// A local sound's instrument as its start names it (RULE-60): a family
/// that plays notes, the synth6581 family (since the engine made its local
/// sound, REQ-7837) or an effect, never a bank; a variant and an option
/// within their ranges (synth8's key mode, or the synth6581 family's
/// clock, `CLOCK_PAL` 0 or `CLOCK_NTSC` 1, both within the key modes'
/// range); synth8's split point a MIDI key. The
/// trusted core's check of a decoder's start, and the instrument process's
/// of the sound helper's (DEC-7605), are this one.
pub(crate) fn check_instrument(family: u8, variant: u8, option: u8, split: u8) -> Result<(), ProtocolError> {
    if !is_local_family(family) {
        return Err(ProtocolError::BadValue("local family"));
    }
    if variant > MAX_VARIANT {
        return Err(ProtocolError::BadValue("local variant"));
    }
    if ![synth8_KEYS_WHOLE, synth8_KEYS_DUAL, synth8_KEYS_SPLIT].contains(&option) {
        return Err(ProtocolError::BadValue("local option"));
    }
    if split > MAX_MIDI_DATA {
        return Err(ProtocolError::BadValue("local split"));
    }
    Ok(())
}

/// The effects' codecs (neoteletext-common `docs/audio/effects.md` section
/// 4, the engine's DEC-7769): each is a local sound only, with no banks.
const EFFECT_CODECS: [Codec; 4] = [Codec::tapeecho, Codec::hallreverb, Codec::bandvocoder, Codec::graphicequaliser];

/// A message for a script's device: a channel voice message as
/// [`check_midi`] takes it, or one of [`REAL_TIME_STATUSES`] with both data
/// bytes 0 (script-api.md section 10.2, operation 33, as DEC-7960 extends it).
///
/// # Errors
/// When the message is none of those.
pub fn check_device_midi(status: u8, data1: u8, data2: u8) -> Result<(), ProtocolError> {
    if is_real_time(status) {
        return if data1 == 0 && data2 == 0 { Ok(()) } else { Err(ProtocolError::BadValue("real-time message")) };
    }
    check_midi(status, data1, data2)
}

/// Holds `image`, a 32-voice dump a script sent its synth7 device
/// (`synth7.bank`, gap M7), as the device's bank index 0: the internal memory
/// its programs 0 to 31 choose among (S7-50, MIDI-59). A cartridge given
/// at the start, index 1, stays. The sound helper's instrument process and
/// the decoder's tracker hold the same.
pub fn hold_bank(banks: &mut Vec<Vec<u8>>, image: Vec<u8>) {
    match banks.first_mut() {
        Some(first) => *first = image,
        None => banks.push(image),
    }
}

/// Whether a local sound may start with the codec `code` (RULE-60): a
/// family that plays notes, an effect ([`EFFECT_CODECS`]) or the synth6581
/// family's chip; never synth7's banks. [`check_instrument`] holds every
/// start to it, and the fuzz targets check against it.
#[must_use]
pub fn is_local_family(code: u8) -> bool {
    Codec::is_family_code(code) || is_effect_code(code) || code == Codec::synth6581.code()
}

/// Whether `code` is an effect's codec, built into this receiver or not.
fn is_effect_code(code: u8) -> bool {
    EFFECT_CODECS.iter().any(|codec| codec.is_effect() && codec.code() == code)
}

/// A channel voice message as RULE-21 carries it: any of
/// [`MIDI_STATUS_KINDS`], each data byte 0 to 127, and a channel
/// pressure's second byte 0 (script-api.md section 10.2, operation 33).
///
/// # Errors
/// When the message is none of those.
pub fn check_midi(status: u8, data1: u8, data2: u8) -> Result<(), ProtocolError> {
    let kind = status & MIDI_KIND_MASK;
    if !MIDI_STATUS_KINDS.contains(&kind) || data1 > MAX_MIDI_DATA || data2 > MAX_MIDI_DATA || (kind == CHANNEL_PRESSURE && data2 != 0) {
        return Err(ProtocolError::BadValue("midi message"));
    }
    Ok(())
}

/// A time offset in tenths of a millisecond, 0 to [`MOST_AT`].
fn at(fields: &mut Fields<'_>) -> Result<u16, ProtocolError> {
    let at = fields.u16()?;
    if at > MOST_AT {
        return Err(ProtocolError::BadValue("time offset"));
    }
    Ok(at)
}

/// Writes one slot of a watch list as [`watch_slot`] reads it.
pub(crate) fn push_watch_slot(payload: &mut Vec<u8>, slot: WatchSlot) {
    payload.push(slot.channel);
    payload.extend_from_slice(&slot.device.to_be_bytes());
    payload.extend_from_slice(&[slot.kind, slot.part]);
}

/// One slot of a watch list, each field within its range (RULE-33 item
/// 1): a level has part 0 and is the audio channel's, of no one device.
pub(crate) fn watch_slot(fields: &mut Fields<'_>) -> Result<WatchSlot, ProtocolError> {
    let slot = WatchSlot { channel: channel(fields)?, device: fields.u16()?, kind: fields.u8()?, part: fields.u8()? };
    let kinds = [WATCH_LEVEL, WATCH_ENVELOPE_STAGE, WATCH_ENVELOPE_LEVEL, WATCH_VOICES, WATCH_BANDS];
    let channels = slot.kind == WATCH_LEVEL || slot.kind == WATCH_BANDS;
    let part_most = if slot.kind == WATCH_BANDS { u8::try_from(SPECTRUM_BANDS.saturating_sub(1)).unwrap_or(u8::MAX) } else { MAX_PART };
    if !kinds.contains(&slot.kind) || slot.part > part_most || (slot.kind == WATCH_LEVEL && slot.part != 0) || (channels && slot.device != CHANNEL_DEVICE) {
        return Err(ProtocolError::BadValue("watch slot"));
    }
    Ok(slot)
}

fn rate(fields: &mut Fields<'_>) -> Result<u32, ProtocolError> {
    let rate_hz = fields.u32()?;
    if !SAMPLE_RATES.contains(&rate_hz) {
        return Err(ProtocolError::BadValue("sample rate"));
    }
    Ok(rate_hz)
}

fn sound(fields: &mut Fields<'_>) -> Result<Sound, ProtocolError> {
    Ok(Sound { handle: fields.u8()?, generation: fields.u16()? })
}

fn channel(fields: &mut Fields<'_>) -> Result<u8, ProtocolError> {
    let channel = fields.u8()?;
    if channel >= CHANNELS {
        return Err(ProtocolError::BadValue("audio channel"));
    }
    Ok(channel)
}

fn gain(fields: &mut Fields<'_>) -> Result<u8, ProtocolError> {
    let gain = fields.u8()?;
    if gain > MAX_GAIN {
        return Err(ProtocolError::BadValue("gain"));
    }
    Ok(gain)
}

fn fade(fields: &mut Fields<'_>) -> Result<u16, ProtocolError> {
    let fade = fields.u16()?;
    if !(MIN_FADE_MS..=MAX_FADE_MS).contains(&fade) {
        return Err(ProtocolError::BadValue("fade"));
    }
    Ok(fade)
}
