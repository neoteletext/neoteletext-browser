//! What the browser's trusted core and channel fetcher do for a script's
//! sound files and its stream (the script API's section 3.5 and section
//! 12.8; neoteletext-common's DEC-7649), done here for a run: the
//! decoder's own sound keeper (`decoder::scripts::sound::Keeper`) asks,
//! and this answers from the channel's files ([`ChannelFiles`]).
//!
//! - **A load** (`SoundAsk::Wanted`) is answered as the fetcher answers
//!   one: the whole file in pieces of at most [`MAX_SOUND_PIECE_BYTES`],
//!   or a failure, never more than [`MAX_SOUND_FILE_BYTES`].
//! - **A stream** (`SoundAsk::StreamOpen`) is answered as the trusted core
//!   answers one from a ranged request: a head that starts at the place
//!   asked for, then pieces of at most [`MAX_STREAM_PIECE_BYTES`] as the
//!   room the keeper grants allows ([`FETCH_WINDOW_BYTES`] at first, as a
//!   web client's window, and `SoundAsk::StreamMore` after), then the end.
//!
//! A name is taken only by the engine's rule for a sound file's address
//! (`neoteletext_web::sounds::may_load`): a file directly in the channel's
//! folder, and nowhere else. Everything is answered at once, in the step
//! it was asked in, so a run is the same every time.

use std::io::Cursor;

use neoteletext_core::types::SoundName;
use neoteletext_web::url::Url;
use protocol::decoder::script::ScriptReport;
use protocol::decoder::{FromDecoder, read_from_decoder};
use protocol::script::sound::{
    FetchFailure, MAX_SOUND_FILE_BYTES, MAX_SOUND_PIECE_BYTES, MAX_STREAM_FILE_BYTES, MAX_STREAM_PIECE_BYTES, SoundAnswer, SoundAsk, SoundPiece,
};
use protocol::web::FETCH_WINDOW_BYTES;

use crate::channel_files::{ChannelFiles, read_whole};

/// A stream file being read.
#[derive(Clone, Debug)]
struct Reading {
    stream: u8,
    request: u16,
    name: SoundName,
    /// The next byte to give.
    next: u64,
    /// The file's whole length.
    total: u64,
    /// The bytes the keeper has room for.
    room: u64,
}

/// What a run has done of its scripts' sound files, for its log.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Served {
    /// The sound files given whole, by name.
    pub loaded: Vec<String>,
    /// The stream files opened, by name, with the byte each was opened at.
    pub streamed: Vec<(String, u64)>,
    /// The names asked for that were not given, and why.
    pub failed: Vec<(String, FetchFailure)>,
}

/// The runner's side of a script's sound files and its stream.
#[derive(Debug)]
pub struct SoundService {
    /// The channel's folder, whose files alone may be sound files.
    folder: Option<Url>,
    reading: Vec<Reading>,
    /// What was served, for the log, taken by [`Self::take_served`].
    served: Served,
}

impl SoundService {
    /// The service of the channel at `channel_url`; an address that is no
    /// channel's refuses every name.
    #[must_use]
    pub fn new(channel_url: &str) -> Self {
        Self { folder: Url::parse(channel_url).ok(), reading: Vec::new(), served: Served::default() }
    }

    /// Whether the sound file `name` may be loaded, by the engine's rule.
    fn may_load(&self, name: SoundName) -> bool {
        self.folder
            .as_ref()
            .is_some_and(|folder| neoteletext_web::sounds::sound_url(folder, name).is_ok_and(|url| neoteletext_web::sounds::may_load(folder, name, &url)))
    }

    /// What was served since the last call.
    pub fn take_served(&mut self) -> Served {
        core::mem::take(&mut self.served)
    }

    /// The asks among what the keeper wrote for the trusted core. What is
    /// not a sound ask is not the keeper's to write, and is ignored; so
    /// is anything after bytes that do not read.
    #[must_use]
    pub fn asks(written: &[u8]) -> Vec<SoundAsk> {
        let mut input = Cursor::new(written);
        let mut asks = Vec::new();
        while let Ok(Some(message)) = read_from_decoder(&mut input) {
            if let FromDecoder::Script(ScriptReport::Sound(ask)) = message {
                asks.push(ask);
            }
        }
        asks
    }

    /// The answers to one ask.
    pub fn answer(&mut self, ask: SoundAsk, files: &mut dyn ChannelFiles) -> Vec<SoundAnswer> {
        match ask {
            SoundAsk::Wanted { load, name } => self.load(load, name, files),
            SoundAsk::StreamOpen { stream, request, name, from_byte } => self.open(stream, request, name, from_byte, files),
            SoundAsk::StreamMore { stream, request, bytes } => {
                if let Some(reading) = self.reading.iter_mut().find(|reading| reading.stream == stream && reading.request == request) {
                    reading.room = reading.room.saturating_add(u64::from(bytes));
                }
                Vec::new()
            }
            SoundAsk::StreamClose { stream, request } => {
                self.reading.retain(|reading| !(reading.stream == stream && reading.request == request));
                Vec::new()
            }
        }
    }

    /// A load or a stream that was not given, for the log.
    fn failed(&mut self, name: SoundName, reason: FetchFailure) {
        self.served.failed.push((name.as_str().to_owned(), reason));
    }

    /// Why the file `name` cannot be loaded or streamed, when it cannot:
    /// refused by the engine's rule, missing, or longer than `most`.
    fn refusal(&self, name: SoundName, files: &mut dyn ChannelFiles, most: u64) -> Result<u64, FetchFailure> {
        if !self.may_load(name) {
            return Err(FetchFailure::Refused);
        }
        let piece = files.read(name.as_str(), 0, 0).ok_or(FetchFailure::Status)?;
        if piece.total == 0 {
            return Err(FetchFailure::Status);
        }
        if piece.total > most {
            return Err(FetchFailure::TooLarge);
        }
        Ok(piece.total)
    }

    fn load(&mut self, load: u16, name: SoundName, files: &mut dyn ChannelFiles) -> Vec<SoundAnswer> {
        let most = u64::try_from(MAX_SOUND_FILE_BYTES).unwrap_or(u64::MAX);
        let read = self.refusal(name, files, most).and_then(|_| read_whole(files, name.as_str(), MAX_SOUND_FILE_BYTES).ok_or(FetchFailure::Network));
        let bytes = match read.and_then(|bytes| u32::try_from(bytes.len()).map(|total| (bytes, total)).map_err(|_| FetchFailure::TooLarge)) {
            Ok(read) => read,
            Err(reason) => {
                self.failed(name, reason);
                return vec![SoundAnswer::Failed { load, reason }];
            }
        };
        let (bytes, total) = bytes;
        self.served.loaded.push(name.as_str().to_owned());
        let mut answers = Vec::new();
        let mut offset = 0_u32;
        for chunk in bytes.chunks(MAX_SOUND_PIECE_BYTES) {
            answers.push(SoundAnswer::Piece(SoundPiece { load, total, offset, bytes: chunk.to_vec() }));
            offset = offset.saturating_add(u32::try_from(chunk.len()).unwrap_or(u32::MAX));
        }
        answers
    }

    fn open(&mut self, stream: u8, request: u16, name: SoundName, from_byte: u64, files: &mut dyn ChannelFiles) -> Vec<SoundAnswer> {
        let total =
            match self.refusal(name, files, MAX_STREAM_FILE_BYTES).and_then(|total| if from_byte > total { Err(FetchFailure::Range) } else { Ok(total) }) {
                Ok(total) => total,
                Err(reason) => {
                    self.failed(name, reason);
                    return vec![SoundAnswer::StreamFailed { stream, request, reason }];
                }
            };
        self.served.streamed.push((name.as_str().to_owned(), from_byte));
        // A stream has one request open at a time: a new one replaces it.
        self.reading.retain(|reading| reading.stream != stream);
        self.reading.push(Reading { stream, request, name, next: from_byte, total, room: u64::from(FETCH_WINDOW_BYTES) });
        vec![SoundAnswer::StreamHead { stream, request, start_byte: from_byte, total_bytes: Some(total) }]
    }

    /// The pieces every open stream has room for, and the end of each
    /// stream given whole, which is then forgotten.
    pub fn pump(&mut self, files: &mut dyn ChannelFiles) -> Vec<SoundAnswer> {
        let mut answers = Vec::new();
        let mut done = Vec::new();
        for reading in &mut self.reading {
            while reading.next < reading.total && reading.room > 0 {
                let most =
                    usize::try_from(reading.room.min(reading.total.saturating_sub(reading.next))).unwrap_or(MAX_STREAM_PIECE_BYTES).min(MAX_STREAM_PIECE_BYTES);
                let Some(piece) = files.read(reading.name.as_str(), reading.next, most).filter(|piece| !piece.bytes.is_empty()) else {
                    answers.push(SoundAnswer::StreamFailed { stream: reading.stream, request: reading.request, reason: FetchFailure::Network });
                    done.push((reading.stream, reading.request));
                    break;
                };
                let length = u64::try_from(piece.bytes.len()).unwrap_or(u64::MAX);
                reading.next = reading.next.saturating_add(length);
                reading.room = reading.room.saturating_sub(length);
                answers.push(SoundAnswer::StreamPiece { stream: reading.stream, request: reading.request, bytes: piece.bytes });
            }
            if reading.next >= reading.total && !done.contains(&(reading.stream, reading.request)) {
                answers.push(SoundAnswer::StreamEnd { stream: reading.stream, request: reading.request });
                done.push((reading.stream, reading.request));
            }
        }
        self.reading.retain(|reading| !done.contains(&(reading.stream, reading.request)));
        answers
    }
}
