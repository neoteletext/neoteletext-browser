//! A script's sound files and its stream as the decoder's own audio
//! receiver takes them (the script API's version 2, section 3.5;
//! neoteletext-common's DEC-7649 items 1, 2 and 5; TODO-7650).
//!
//! **Every byte is the decoder's own writing.** A sound file and a stream
//! file are untrusted: each is read with the engine's own readers
//! (`neoteletext_audio::sound_file`), and only then are its records written
//! again here, under handles of the range the receiver reserved for the
//! port ([`SCRIPT_HANDLES`]) and a generation this process chose, and
//! given to the receiver through `push_reserved_record`, which reads
//! nothing else. A file's own handles, generations and anything but its
//! OBJECT and DATA records never reach the receiver.

use neoteletext_audio::port::SoundId;
use neoteletext_audio::record::{
    Control, DATA_FIXED, OBJECT_FIXED, Operation as ControlOperation, Record, TAG_BANKS, TYPE_DATA, TYPE_OBJECT, parse, split_versioned, write_version,
};
use neoteletext_audio::sound_file::{Refusal, check_sounds};
use neoteletext_audio::{MAX_RECORD, ttau};
use protocol::audio::MAX_SOUND_SAMPLES;
use protocol::script::sound::{LoadedSound, MAX_SOUND_LABEL_BYTES, SCRIPT_HANDLES, SCRIPT_STREAM_HANDLE};

use super::{AUDIO_ARENA, Engine};
use crate::voice_sink::Outbox;

/// A sound's label as a script is told it (section 3.5): its bytes read
/// as UTF-8, each malformed sequence a replacement character, its control
/// characters left out; none when that is longer than the script link
/// carries. The engine bounds a label's bytes as written (`MAX_LABEL`) but
/// not its encoding, and each malformed byte grows to three: a label so
/// grown, or one of control characters alone, made the decoder refuse its
/// own step, whose reader holds a label to plain text of at most
/// [`MAX_SOUND_LABEL_BYTES`] (REQ-8058).
pub(crate) fn told_label(raw: &[u8]) -> Option<String> {
    let label: String = String::from_utf8_lossy(raw).chars().filter(|character| !character.is_control()).collect();
    (label.len() <= MAX_SOUND_LABEL_BYTES).then_some(label)
}

/// The bytes of a tag's head in an OBJECT: its number and its length.
const TAG_HEAD: usize = 2;
/// Where an OBJECT's and a DATA record's generation sits in its body,
/// after the handle (the audio profile's record layouts).
const GENERATION_AT: usize = 1;
/// The bytes of a generation.
const GENERATION_BYTES: usize = 2;
/// Where a DATA record's first block sits in its body.
const FIRST_BLOCK_AT: usize = GENERATION_AT + GENERATION_BYTES;
const _: () = assert!(FIRST_BLOCK_AT + 2 == DATA_FIXED);
/// Milliseconds in a second.
const MILLISECONDS: u64 = 1_000;

/// Why a sound file was not loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadRefused {
    /// The file breaks a rule of a sound file.
    File(Refusal),
    /// More sounds than the handles free.
    Handles,
    /// A bound of the script API it would pass, by name.
    Bound(&'static str),
}

/// A sound file's sounds as the receiver now holds them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loaded {
    /// The sounds, in the file's order.
    pub sounds: Vec<LoadedSound>,
    /// The handles they hold, the same order.
    pub handles: Vec<u8>,
    /// The milliseconds of sound they hold.
    pub milliseconds: u64,
}

/// `body` with its handle and its generation set to `handle` and
/// `generation`, the place both records begin with.
fn renumber(body: &mut [u8], handle: u8, generation: u16) {
    if let Some(first) = body.first_mut() {
        *first = handle;
    }
    if let Some(place) = body.get_mut(GENERATION_AT..GENERATION_AT + GENERATION_BYTES) {
        place.copy_from_slice(&generation.to_be_bytes());
    }
}

/// The banks an OBJECT's body names, each renamed by `rename`: its tags
/// after the fixed fields, read as the record's own reader reads them.
fn rename_banks(body: &mut [u8], rename: &dyn Fn(u8) -> Option<u8>) -> Option<()> {
    let mut at = OBJECT_FIXED;
    while at < body.len() {
        let tag = *body.get(at)?;
        let length = usize::from(*body.get(at.checked_add(1)?)?);
        let start = at.checked_add(TAG_HEAD)?;
        let end = start.checked_add(length)?;
        if tag == TAG_BANKS {
            for bank in body.get_mut(start..end)? {
                *bank = rename(*bank)?;
            }
        }
        at = end;
    }
    Some(())
}

/// The record of `kind` around `body`, at the profile version `version`.
fn framed(version: u8, kind: u8, body: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![0_u8; MAX_RECORD];
    let length = write_version(version, kind, body, &mut out)?;
    out.truncate(length);
    Some(out)
}

impl Engine {
    /// Reserves the handles of a script's sounds in the receiver, or gives
    /// them back: from the first script of a channel to its last.
    pub fn script_sound_reserve(&mut self, reserved: bool) {
        let handles = reserved.then_some(SCRIPT_HANDLES);
        self.audio.reserve(handles, &mut Outbox::new(&mut self.sounds, &mut self.heard));
    }

    /// Loads the sound file `file` into the receiver: its sounds under
    /// the handles `free` gives, in order, all of generation
    /// `generation`, if they last at most `most_milliseconds` together.
    /// Nothing reaches the receiver unless all of it does.
    ///
    /// # Errors
    /// The rule of a sound file it breaks, too few handles free, a stored
    /// sound longer than the browser plays (`MAX_SOUND_SAMPLES`), or more
    /// than `most_milliseconds` of sound (`MAX_LOADED_SOUND_SECONDS`).
    pub fn script_sound_load(&mut self, file: &[u8], free: &[u8], generation: u16, most_milliseconds: u64) -> Result<Loaded, LoadRefused> {
        // The receiver's own reading, into a store of the receiver's size.
        let mut arena = vec![0_u8; AUDIO_ARENA];
        let mut handles: Vec<(u8, u8)> = Vec::new();
        let mut too_many = false;
        let mut too_long = false;
        let mut kinds = Vec::new();
        check_sounds(file, &mut arena, &mut |found| {
            // A sound of samples, which the sound helper is given whole;
            // an event sound is rendered as it plays, and a bank is data.
            too_long |= !found.codec.is_event() && !found.codec.is_bank() && found.samples > MAX_SOUND_SAMPLES;
            match free.get(handles.len()) {
                Some(&handle) => {
                    handles.push((found.handle, handle));
                    // N6 (script-api.md section 3.5.11): the kind a script
                    // is told of each sound.
                    kinds.push((found.handle, (found.codec.code(), found.variant, found.local)));
                }
                None => too_many = true,
            }
        })
        .map_err(LoadRefused::File)?;
        if too_many {
            return Err(LoadRefused::Handles);
        }
        if too_long {
            return Err(LoadRefused::Bound("MAX_SOUND_SAMPLES"));
        }
        let rename = |handle: u8| handles.iter().find(|(own, _)| *own == handle).map(|(_, given)| *given);
        let mut records = Vec::new();
        let mut sounds = Vec::new();
        let mut milliseconds = 0_u64;
        let damaged = LoadRefused::File(Refusal::Damaged(0));
        for record in ttau::records(file) {
            let (version, kind, body) = split_versioned(record).map_err(|_| damaged)?;
            let mut body = body.to_vec();
            let own = *body.first().ok_or(damaged)?;
            let handle = rename(own).ok_or(damaged)?;
            if kind == TYPE_OBJECT {
                let Ok(Record::Object(object)) = parse(record) else { return Err(damaged) };
                let duration = u64::from(object.samples).saturating_mul(MILLISECONDS).checked_div(u64::from(object.rate_hz)).unwrap_or(0);
                let label = told_label(object.label.unwrap_or_default()).filter(|label| !label.is_empty()).ok_or(damaged)?;
                if object.codec.is_some_and(|codec| !codec.is_bank()) {
                    milliseconds = milliseconds.saturating_add(duration);
                    let (codec, variant, local) = kinds.iter().find(|(file_handle, _)| *file_handle == own).map_or((0, 0, false), |(_, kind)| *kind);
                    sounds.push(LoadedSound { handle, duration_ms: u32::try_from(duration).unwrap_or(u32::MAX), codec, variant, local, label });
                }
                rename_banks(&mut body, &rename).ok_or(damaged)?;
            } else if kind != TYPE_DATA {
                return Err(damaged);
            }
            renumber(&mut body, handle, generation);
            records.push(framed(version, kind, &body).ok_or(damaged)?);
        }
        if milliseconds > most_milliseconds {
            return Err(LoadRefused::Bound("MAX_LOADED_SOUND_SECONDS"));
        }
        let mut sink = Outbox::new(&mut self.sounds, &mut self.heard);
        for record in &records {
            self.audio.push_reserved_record(record, &mut sink);
        }
        Ok(Loaded { sounds, handles: handles.iter().map(|(_, given)| *given).collect(), milliseconds })
    }

    /// Announces a stream as a live sound on the stream's handle, from the
    /// stream file's own first record `object`, as generation
    /// `generation`. Whether the record read.
    pub fn script_stream_object(&mut self, object: &[u8], generation: u16) -> bool {
        let Ok((version, kind, body)) = split_versioned(object) else { return false };
        if kind != TYPE_OBJECT {
            return false;
        }
        let mut body = body.to_vec();
        renumber(&mut body, SCRIPT_STREAM_HANDLE, generation);
        let Some(record) = framed(version, kind, &body) else { return false };
        self.audio.push_reserved_record(&record, &mut Outbox::new(&mut self.sounds, &mut self.heard));
        true
    }

    /// Gives the stream's live sound of generation `generation` the
    /// packets `packets`, back to back, numbered from `first`.
    pub fn script_stream_blocks(&mut self, generation: u16, first: u16, packets: &[u8]) {
        let mut body = Vec::with_capacity(DATA_FIXED.saturating_add(packets.len()));
        body.push(SCRIPT_STREAM_HANDLE);
        body.extend_from_slice(&generation.to_be_bytes());
        body.extend_from_slice(&first.to_be_bytes());
        body.extend_from_slice(packets);
        if let Some(record) = framed(neoteletext_audio::BASE_PROFILE_VERSION, TYPE_DATA, &body) {
            self.audio.push_reserved_record(&record, &mut Outbox::new(&mut self.sounds, &mut self.heard));
        }
    }

    /// The script's stream plays at `rate` hundredths of its speed, its
    /// pitch kept, from the samples decoded next (section 3.5.9; DEC-8300
    /// item 5).
    pub fn script_stream_rate(&mut self, rate: u16) {
        self.heard.set_stream_rate(rate);
    }

    /// The script's stream's next generation begins at block `first` of
    /// the file; a span of its peaks covers `span_blocks` blocks
    /// (section 3.5.9's `peaks`; DEC-8300 item 7).
    pub fn script_stream_peaks_from(&mut self, first: u32, span_blocks: u32) {
        self.heard.stream_peaks_from(first, span_blocks);
    }

    /// The script's stream's spans decoded whole since last taken, by
    /// index, in the order decoded.
    pub fn take_script_stream_peaks(&mut self) -> Vec<(u32, u8)> {
        self.heard.take_stream_peaks()
    }

    /// The stream's live sound of generation `generation` ends after block
    /// `last`.
    pub fn script_stream_end(&mut self, generation: u16, last: u16) {
        let sound = SoundId { handle: SCRIPT_STREAM_HANDLE, generation };
        self.audio.end_live(sound, last, &mut Outbox::new(&mut self.sounds, &mut self.heard));
    }

    /// Plays, stops or sets the gain of a script's own sound on `voice`, as
    /// a rule's command is carried out (the receiver's `rule_command`): of
    /// the page `page`, or of none, so that it plays across pages.
    #[expect(clippy::too_many_arguments, reason = "the CONTROL record's own fields")]
    pub fn script_control(&mut self, voice: u8, operation: ControlOperation, handle: u8, generation: u16, gain: u8, flags: u8, page: Option<u16>) {
        let control = Control {
            channel: voice,
            sequence: 0,
            operation,
            handle,
            generation,
            gain,
            fade_ms: super::script::SCRIPT_FADE_MS,
            flags,
            duck: 0,
            page,
            music: None,
        };
        self.audio.rule_command(&control, &mut Outbox::new(&mut self.sounds, &mut self.heard));
    }
}

#[cfg(test)]
mod label_tests {
    use super::{MAX_SOUND_LABEL_BYTES, told_label};

    /// The replacement character's bytes in UTF-8 (U+FFFD).
    const REPLACEMENT_BYTES: usize = 3;

    /// REQ-8058: a label is told plain and within the script link's bound,
    /// or not at all; a malformed byte is told as a replacement character.
    #[test]
    fn a_label_is_told_within_its_bound_or_not_at_all() {
        assert_eq!(told_label(b"kick\x07 drum").as_deref(), Some("kick drum"));
        assert_eq!(told_label(b"\x01\x02").as_deref(), Some(""));
        let fits = MAX_SOUND_LABEL_BYTES / REPLACEMENT_BYTES;
        assert_eq!(told_label(&vec![0xFF; fits]).map(|label| label.len()), Some(fits * REPLACEMENT_BYTES));
        assert_eq!(told_label(&vec![0xFF; fits + 1]), None);
    }
}
