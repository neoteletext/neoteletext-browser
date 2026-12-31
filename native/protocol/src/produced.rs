//! Messages as their producers can make them (REQ-8058 part 4(b)): for
//! every kind of message on every pipe between the browser's processes
//! whose producer is one of them, what that producer can construct from a
//! state it can reach, and the check that its receiver accepts it: it is
//! written by the producer's writer and read back, whole and unchanged,
//! by the receiver's reader.
//!
//! The fault of 13 December 2026 (DEC-8053) was of this kind: the decoder
//! made a `RulesOpen` of generation 0 carrying its scripts' watch list, as
//! script-api.md section 3.5.8 asks, and the protocol crate's reader,
//! written before scripts could watch anything, refused it; the decoder's
//! writer checks what it writes with that reader, so the decoder refused
//! its own message and was started again without end. Each reader here
//! was written for the messages its author had in mind; a maker here is
//! written from what each producer may construct, field by field within
//! the field's own bound and the rules the producer itself is held to, so
//! that a reader stricter than its producers fails the check.
//!
//! - [`Source`]: the bytes a message's fields are drawn from;
//! - one maker for each pipe, `make(kind, source)`, which makes a message
//!   of the kind numbered `kind`, with `kind_of` its exhaustive inverse, so
//!   that a kind added to a message type and not here fails to compile;
//! - [`check`]: one made message, written and read back.
//!
//! The property test (`tests`) checks every kind of every pipe from many
//! seeds; the fuzz target `produced_messages` checks what a fuzzer's bytes
//! make.

mod decoder;
mod script;
mod sound;
mod source;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::arithmetic_side_effects, reason = "tests")]
mod tests;
mod web;

pub use source::Source;

use crate::ProtocolError;

/// The most characters of a message's description in a disagreement.
const MOST_DESCRIBED: usize = 2_000;

/// A pipe between two of the browser's processes, by its direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pipe {
    /// A decoder to the trusted core (`decoder::write_to_core`).
    DecoderToCore,
    /// The trusted core to a decoder (`decoder::write_to_decoder`).
    CoreToDecoder,
    /// A decoder to its script host, relayed (`script::write_to_host`).
    DecoderToHost,
    /// A script host to its decoder, relayed (`script::write_to_decoder`).
    HostToDecoder,
    /// The trusted core to the sound helper (`sound::write_to_sound`).
    CoreToSound,
    /// The sound helper to the trusted core (`sound::write_from_sound`).
    SoundToCore,
    /// A script host's request of the web client (`web::write_request`).
    HostToWebClient,
    /// The web client's answer to a script host (`web::write_answer`).
    WebClientToHost,
}

impl Pipe {
    /// Every pipe.
    pub const ALL: [Self; 8] = [
        Self::DecoderToCore,
        Self::CoreToDecoder,
        Self::DecoderToHost,
        Self::HostToDecoder,
        Self::CoreToSound,
        Self::SoundToCore,
        Self::HostToWebClient,
        Self::WebClientToHost,
    ];

    /// How many kinds of message its maker numbers, compiled in or not.
    #[must_use]
    pub const fn kinds(self) -> usize {
        match self {
            Self::DecoderToCore => decoder::FROM_DECODER_KINDS,
            Self::CoreToDecoder => decoder::TO_DECODER_KINDS,
            Self::DecoderToHost => script::TO_HOST_KINDS,
            Self::HostToDecoder => script::FROM_HOST_KINDS,
            Self::CoreToSound => sound::TO_SOUND_KINDS,
            Self::SoundToCore => sound::FROM_SOUND_KINDS,
            Self::HostToWebClient => web::REQUEST_KINDS,
            Self::WebClientToHost => web::ANSWER_KINDS,
        }
    }
}

/// A made message its receiver did not take back whole and unchanged.
#[derive(Debug)]
pub struct Disagreement {
    /// The pipe.
    pub pipe: Pipe,
    /// The message's kind, as its maker numbers it.
    pub kind: usize,
    /// The message, described, cut to [`MOST_DESCRIBED`] characters.
    pub message: String,
    /// What went wrong: the writer's or the reader's refusal, or what was
    /// read instead.
    pub error: String,
}

impl core::fmt::Display for Disagreement {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(formatter, "{:?} kind {}: {}: {}", self.pipe, self.kind, self.error, self.message)
    }
}

/// What a check of one made message found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checked {
    /// The kind is compiled out of this build.
    CompiledOut,
    /// Written, and read back whole and unchanged.
    RoundTripped,
    /// The message made is longer than a frame's payload: the writer
    /// refused it with [`ProtocolError::TooLong`], the frame's own bound,
    /// which every producer holds a message within by cutting it into
    /// several (a decoder's channel data, a picture's parts, a script's
    /// source pieces). Its fields were each within their bounds, but
    /// together more than one message carries.
    LongerThanAFrame,
}

fn described(message: &impl core::fmt::Debug) -> String {
    format!("{message:?}").chars().take(MOST_DESCRIBED).collect()
}

/// Writes `message` with `write`, reads it back with `read`, and says
/// whether it came back whole and unchanged.
fn round_trip<T: PartialEq + core::fmt::Debug>(
    pipe: Pipe,
    kind: usize,
    message: &T,
    write: impl FnOnce(&mut Vec<u8>, &T) -> Result<(), ProtocolError>,
    read: impl FnOnce(&mut &[u8]) -> Result<Option<T>, ProtocolError>,
) -> Result<Checked, Disagreement> {
    let disagreement = |error: String| Disagreement { pipe, kind, message: described(message), error };
    let mut bytes = Vec::new();
    match write(&mut bytes, message) {
        Ok(()) => {}
        Err(ProtocolError::TooLong(_)) => return Ok(Checked::LongerThanAFrame),
        Err(error) => return Err(disagreement(format!("its producer's writer refused it: {error}"))),
    }
    let mut input = bytes.as_slice();
    match read(&mut input) {
        Ok(Some(read)) if read == *message && input.is_empty() => Ok(Checked::RoundTripped),
        Ok(Some(read)) if read == *message => Err(disagreement(format!("its receiver's reader left {} bytes unread", input.len()))),
        Ok(Some(read)) => Err(disagreement(format!("its receiver's reader read another message: {}", described(&read)))),
        Ok(None) => Err(disagreement("its receiver's reader read nothing".to_owned())),
        Err(error) => Err(disagreement(format!("its receiver's reader refused it: {error}"))),
    }
}

/// Makes a message of the kind numbered `kind` on `pipe` from `source`, as
/// its producer can make it, writes it with the producer's writer and
/// reads it with the receiver's reader.
///
/// # Errors
/// The disagreement, when the writer refuses the message for anything but
/// its length, or the reader refuses it, leaves some of it, or reads
/// another.
pub fn check(pipe: Pipe, kind: usize, source: &mut Source<'_>) -> Result<Checked, Disagreement> {
    macro_rules! checked {
        ($made:expr, $write:path, $read:path) => {
            match $made {
                Some(message) => round_trip(pipe, kind, &message, |out, message| $write(out, message), |input| $read(input)),
                None => Ok(Checked::CompiledOut),
            }
        };
    }
    match pipe {
        Pipe::DecoderToCore => checked!(decoder::make_from_decoder(kind, source), crate::decoder::write_to_core, crate::decoder::read_from_decoder),
        Pipe::CoreToDecoder => checked!(decoder::make_to_decoder(kind, source), crate::decoder::write_to_decoder, crate::decoder::read_from_core),
        Pipe::DecoderToHost => checked!(script::make_to_host(kind, source), crate::script::write_to_host, crate::script::read_to_host),
        Pipe::HostToDecoder => checked!(script::make_from_host(kind, source), crate::script::write_to_decoder, crate::script::read_to_decoder),
        Pipe::CoreToSound => checked!(sound::make_to_sound(kind, source), crate::sound::write_to_sound, crate::sound::read_to_sound),
        Pipe::SoundToCore => checked!(sound::make_from_sound(kind, source), crate::sound::write_from_sound, crate::sound::read_from_sound),
        Pipe::HostToWebClient => checked!(web::make_request(kind, source), crate::web::write_request, crate::web::read_request),
        Pipe::WebClientToHost => checked!(web::make_answer(kind, source), crate::web::write_answer, crate::web::read_answer),
    }
}

/// The kind number of a message as its maker numbers it, on `pipe`, for
/// the property test's check that each maker makes the kind it is asked
/// for.
#[cfg(test)]
fn kind_made(pipe: Pipe, kind: usize, source: &mut Source<'_>) -> Option<usize> {
    match pipe {
        Pipe::DecoderToCore => decoder::make_from_decoder(kind, source).map(|made| decoder::from_decoder_kind(&made)),
        Pipe::CoreToDecoder => decoder::make_to_decoder(kind, source).map(|made| decoder::to_decoder_kind(&made)),
        Pipe::DecoderToHost => script::make_to_host(kind, source).map(|made| script::to_host_kind(&made)),
        Pipe::HostToDecoder => script::make_from_host(kind, source).map(|made| script::from_host_kind(&made)),
        Pipe::CoreToSound => sound::make_to_sound(kind, source).map(|made| sound::to_sound_kind(&made)),
        Pipe::SoundToCore => sound::make_from_sound(kind, source).map(|made| sound::from_sound_kind(&made)),
        Pipe::HostToWebClient => web::make_request(kind, source).map(|made| web::request_kind(&made)),
        Pipe::WebClientToHost => web::make_answer(kind, source).map(|made| web::answer_kind(&made)),
    }
}
