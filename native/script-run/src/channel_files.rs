//! The channel's files as a run asks for them while it runs: the sound
//! files and stream files its scripts load and play (the script API's
//! section 12.5 items 4 and 5), and, with `--network folder`, the files its
//! scripts fetch from their own channel. A page's file and its scripts are
//! read before the run begins ([`crate::files::gather`]); these are asked
//! for by name, in pieces, as the run needs them, as the browser's decoder
//! asks the trusted core and the fetcher.
//!
//! Three things answer, behind one interface, [`ChannelFiles`]:
//! - a channel's folders on this computer ([`crate::files::Disk`]), read by
//!   the process that is not confined;
//! - that process, asked over the worker's pipes ([`Piped`]), by the
//!   confined worker, which opens no file;
//! - files held in memory ([`Held`]), for the tests.
//!
//! # The pipe
//!
//! Once the worker has read the files it was given, everything it writes
//! is one of these, each after a kind byte; numbers are big-endian:
//!
//! ```text
//! A  name length: u16, name, from: u64, most: u32     a piece of a file asked for
//! S  length: u32, samples                             16-bit little-endian sound, rendered (render)
//! P  number: u64, length: u32, PNG                    a picture, numbered from 0 (render)
//! D  the files of the run, as `blobs` writes them     the end
//! ```
//!
//! and the answer to each `A` comes back on its standard input:
//!
//! ```text
//! Y  total: u64, length: u32, bytes                   the piece, and the file's whole length
//! N                                                   no such file
//! ```
//!
//! Everything read from the other process is held to its bound before
//! anything is allocated for it.

use std::io::{Read, Write};

use crate::blobs::{self, Blob, BlobError};
use crate::limits::{MAX_ASKED_NAME_BYTES, MAX_BLOB_BYTES, MAX_FILE_PIECE_BYTES, MAX_SOUND_CHUNK_BYTES};

/// The kind byte of a piece of a file asked for.
pub const KIND_ASK: u8 = b'A';
/// The kind byte of a run's sound, rendered.
pub const KIND_SOUND: u8 = b'S';
/// The kind byte of a frame.
pub const KIND_FRAME: u8 = b'P';
/// The kind byte of the run's files, which end it.
pub const KIND_DONE: u8 = b'D';
/// The kind byte of a piece given.
pub const KIND_PIECE: u8 = b'Y';
/// The kind byte of a file that is not there.
pub const KIND_MISSING: u8 = b'N';

/// A piece of a file: its bytes and the file's whole length.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    /// The bytes, from where they were asked for.
    pub bytes: Vec<u8>,
    /// The file's whole length.
    pub total: u64,
}

/// The files of the channel a run shows, by their names in its folder.
pub trait ChannelFiles {
    /// Up to `most` bytes of the file `name` from its byte `from`, and its
    /// whole length; nothing when there is no such file, the name is not
    /// one a channel's file has ([`is_file_name`]), or it cannot be read.
    /// Fewer than `most` bytes come only at the file's end.
    fn read(&mut self, name: &str, from: u64, most: usize) -> Option<Piece>;
}

/// No files: a run that has no folder, which every name misses.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoFiles;

impl ChannelFiles for NoFiles {
    fn read(&mut self, _name: &str, _from: u64, _most: usize) -> Option<Piece> {
        None
    }
}

/// Whether `name` is the name of a file of a channel's folder as a run may
/// ask for it: one to [`MAX_ASKED_NAME_BYTES`] of visible ASCII, its parts
/// between `/` each a plain name that does not begin with a dot, so that
/// it never leaves the folder or names a hidden file. A sound file's name
/// (`neoteletext_core::types::SoundName`) is always one.
#[must_use]
pub fn is_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_ASKED_NAME_BYTES
        && name.bytes().all(|byte| byte.is_ascii_graphic() && byte != b'\\' && byte != b':')
        && name.split('/').all(|part| !part.is_empty() && !part.starts_with('.'))
}

/// The whole of the file `name`, when it is at most `most` bytes long.
pub fn read_whole(files: &mut dyn ChannelFiles, name: &str, most: usize) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    loop {
        let from = u64::try_from(bytes.len()).ok()?;
        let piece = files.read(name, from, MAX_FILE_PIECE_BYTES.min(most.saturating_sub(bytes.len()).saturating_add(1)))?;
        if piece.total > u64::try_from(most).unwrap_or(u64::MAX) {
            return None;
        }
        let done = piece.bytes.is_empty();
        bytes.extend_from_slice(&piece.bytes);
        if u64::try_from(bytes.len()).ok()? >= piece.total {
            return Some(bytes);
        }
        if done {
            return None;
        }
    }
}

/// Files held in memory, by name: what a test gives a run.
#[derive(Clone, Debug, Default)]
pub struct Held(pub Vec<Blob>);

impl ChannelFiles for Held {
    fn read(&mut self, name: &str, from: u64, most: usize) -> Option<Piece> {
        if !is_file_name(name) {
            return None;
        }
        let (_, bytes) = self.0.iter().find(|(held, _)| held == name)?;
        let start = usize::try_from(from).ok()?.min(bytes.len());
        let end = start.saturating_add(most).min(bytes.len());
        Some(Piece { bytes: bytes.get(start..end)?.to_vec(), total: u64::try_from(bytes.len()).ok()? })
    }
}

fn number<const N: usize>(input: &mut dyn Read) -> Result<[u8; N], BlobError> {
    let mut bytes = [0_u8; N];
    input.read_exact(&mut bytes).map_err(BlobError::Io)?;
    Ok(bytes)
}

/// Reads `length` bytes, as they arrive, so that a length that lies
/// allocates only what was really sent.
fn bytes_of(input: &mut dyn Read, length: usize) -> Result<Vec<u8>, BlobError> {
    let mut bytes = Vec::new();
    let taken = input.take(u64::try_from(length).unwrap_or(u64::MAX)).read_to_end(&mut bytes).map_err(BlobError::Io)?;
    if taken == length { Ok(bytes) } else { Err(BlobError::Io(std::io::ErrorKind::UnexpectedEof.into())) }
}

/// The worker's end of the pipe: what it asks of the process that reads
/// the disk, and what it sends it of a render.
pub struct Piped<In: Read, Out: Write> {
    input: In,
    output: Out,
    /// The pipe failed: nothing more is asked, and every file is missing.
    broken: bool,
}

impl<In: Read, Out: Write> Piped<In, Out> {
    /// The pipe, from the worker's standard input and output.
    pub const fn new(input: In, output: Out) -> Self {
        Self { input, output, broken: false }
    }

    fn ask(&mut self, name: &str, from: u64, most: usize) -> Result<Option<Piece>, BlobError> {
        let name_length = u16::try_from(name.len()).map_err(|_| BlobError::Bad("name"))?;
        let most = u32::try_from(most.min(MAX_FILE_PIECE_BYTES)).map_err(|_| BlobError::Bad("length"))?;
        let mut message = vec![KIND_ASK];
        message.extend_from_slice(&name_length.to_be_bytes());
        message.extend_from_slice(name.as_bytes());
        message.extend_from_slice(&from.to_be_bytes());
        message.extend_from_slice(&most.to_be_bytes());
        self.output.write_all(&message).map_err(BlobError::Io)?;
        self.output.flush().map_err(BlobError::Io)?;
        let [kind] = number::<1>(&mut self.input)?;
        match kind {
            KIND_MISSING => Ok(None),
            KIND_PIECE => {
                let total = u64::from_be_bytes(number::<8>(&mut self.input)?);
                let length = usize::try_from(u32::from_be_bytes(number::<4>(&mut self.input)?)).map_err(|_| BlobError::Bad("length"))?;
                if length > usize::try_from(most).unwrap_or(usize::MAX) {
                    return Err(BlobError::Bad("length"));
                }
                Ok(Some(Piece { bytes: bytes_of(&mut self.input, length)?, total }))
            }
            _ => Err(BlobError::Bad("answer")),
        }
    }

    /// Sends rendered sound, in pieces of at most
    /// [`MAX_SOUND_CHUNK_BYTES`].
    ///
    /// # Errors
    /// When the pipe fails.
    pub fn send_sound(&mut self, samples: &[i16]) -> Result<(), BlobError> {
        let bytes: Vec<u8> = samples.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        for chunk in bytes.chunks(MAX_SOUND_CHUNK_BYTES) {
            let length = u32::try_from(chunk.len()).map_err(|_| BlobError::Bad("length"))?;
            self.output.write_all(&[KIND_SOUND]).map_err(BlobError::Io)?;
            self.output.write_all(&length.to_be_bytes()).map_err(BlobError::Io)?;
            self.output.write_all(chunk).map_err(BlobError::Io)?;
        }
        Ok(())
    }

    /// Sends a picture, numbered from 0.
    ///
    /// # Errors
    /// When the pipe fails, or the picture is longer than a file passed.
    pub fn picture(&mut self, number: u64, png: &[u8]) -> Result<(), BlobError> {
        let length = u32::try_from(png.len()).ok().filter(|_| png.len() <= MAX_BLOB_BYTES).ok_or(BlobError::Bad("length"))?;
        self.output.write_all(&[KIND_FRAME]).map_err(BlobError::Io)?;
        self.output.write_all(&number.to_be_bytes()).map_err(BlobError::Io)?;
        self.output.write_all(&length.to_be_bytes()).map_err(BlobError::Io)?;
        self.output.write_all(png).map_err(BlobError::Io)
    }

    /// Sends the run's files, which end it.
    ///
    /// # Errors
    /// When the pipe fails or a file is out of its bounds.
    pub fn done(&mut self, made: &[Blob]) -> Result<(), BlobError> {
        self.output.write_all(&[KIND_DONE]).map_err(BlobError::Io)?;
        blobs::write(&mut self.output, made)
    }
}

impl<In: Read, Out: Write> ChannelFiles for Piped<In, Out> {
    fn read(&mut self, name: &str, from: u64, most: usize) -> Option<Piece> {
        if self.broken || !is_file_name(name) {
            return None;
        }
        let asked = self.ask(name, from, most);
        self.broken = asked.is_err();
        asked.ok().flatten()
    }
}

/// What is done with a render's sound and pictures as they come: kept by
/// the process that writes files.
pub trait Rendered {
    /// Rendered sound: mono, 16-bit, 48 kHz.
    ///
    /// # Errors
    /// Why it could not be kept, for the person running the render.
    fn sound(&mut self, samples: &[i16]) -> Result<(), String>;
    /// A picture of the page, as a PNG, numbered from 0.
    ///
    /// # Errors
    /// Why it could not be kept.
    fn frame(&mut self, number: u64, png: &[u8]) -> Result<(), String>;
}

/// Everything outside a run that it reaches while it runs: its channel's
/// files, and where its sound and pictures go.
pub trait Outside: ChannelFiles + Rendered {}

impl<Both: ChannelFiles + Rendered> Outside for Both {}

impl Rendered for NoFiles {
    fn sound(&mut self, _samples: &[i16]) -> Result<(), String> {
        Ok(())
    }

    fn frame(&mut self, _number: u64, _png: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

impl Rendered for Held {
    fn sound(&mut self, _samples: &[i16]) -> Result<(), String> {
        Ok(())
    }

    fn frame(&mut self, _number: u64, _png: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

impl<In: Read, Out: Write> Rendered for Piped<In, Out> {
    fn sound(&mut self, samples: &[i16]) -> Result<(), String> {
        self.send_sound(samples).map_err(|error| error.to_string())
    }

    fn frame(&mut self, number: u64, png: &[u8]) -> Result<(), String> {
        self.picture(number, png).map_err(|error| error.to_string())
    }
}

/// The other end of the pipe, in the process that reads the disk: answers
/// what the worker asks from `files`, hands its sound and frames to
/// `rendered`, and gives its files when it is done.
///
/// # Errors
/// The pipe failed, the worker broke its form, or what it rendered could
/// not be kept.
pub fn serve(input: &mut dyn Read, output: &mut dyn Write, files: &mut dyn ChannelFiles, rendered: &mut dyn Rendered) -> Result<Vec<Blob>, String> {
    let fail = |error: BlobError| error.to_string();
    loop {
        let [kind] = number::<1>(input).map_err(fail)?;
        match kind {
            KIND_ASK => {
                let length = usize::from(u16::from_be_bytes(number::<2>(input).map_err(fail)?));
                if length > MAX_ASKED_NAME_BYTES {
                    return Err(fail(BlobError::Bad("name")));
                }
                let name = String::from_utf8(bytes_of(input, length).map_err(fail)?).map_err(|_| fail(BlobError::Bad("name")))?;
                let from = u64::from_be_bytes(number::<8>(input).map_err(fail)?);
                let most = usize::try_from(u32::from_be_bytes(number::<4>(input).map_err(fail)?)).unwrap_or(usize::MAX).min(MAX_FILE_PIECE_BYTES);
                let mut answer = Vec::new();
                match files.read(&name, from, most) {
                    Some(piece) if piece.bytes.len() <= most => {
                        answer.push(KIND_PIECE);
                        answer.extend_from_slice(&piece.total.to_be_bytes());
                        answer.extend_from_slice(&u32::try_from(piece.bytes.len()).unwrap_or(0).to_be_bytes());
                        answer.extend_from_slice(&piece.bytes);
                    }
                    _ => answer.push(KIND_MISSING),
                }
                output.write_all(&answer).and_then(|()| output.flush()).map_err(|error| fail(BlobError::Io(error)))?;
            }
            KIND_SOUND => {
                let length = usize::try_from(u32::from_be_bytes(number::<4>(input).map_err(fail)?)).unwrap_or(usize::MAX);
                if length > MAX_SOUND_CHUNK_BYTES || length % 2 != 0 {
                    return Err(fail(BlobError::Bad("length")));
                }
                let bytes = bytes_of(input, length).map_err(fail)?;
                let samples: Vec<i16> = bytes.as_chunks::<2>().0.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
                rendered.sound(&samples)?;
            }
            KIND_FRAME => {
                let picture = u64::from_be_bytes(number::<8>(input).map_err(fail)?);
                let length = usize::try_from(u32::from_be_bytes(number::<4>(input).map_err(fail)?)).unwrap_or(usize::MAX);
                if length > MAX_BLOB_BYTES {
                    return Err(fail(BlobError::Bad("length")));
                }
                let png = bytes_of(input, length).map_err(fail)?;
                rendered.frame(picture, &png)?;
            }
            KIND_DONE => return blobs::read(input).map_err(fail),
            _ => return Err(fail(BlobError::Bad("kind"))),
        }
    }
}
