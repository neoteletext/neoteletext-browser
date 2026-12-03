//! A channel's data, read from a file on this computer: a T42 recording or
//! a TTI page file, or a folder of page files read in name order, the only
//! formats the browser opens (DEC-1762). The trusted core never parses these
//! bytes; it hands them to the channel's decoder at once, in pieces within
//! the protocol's bound, as a fetcher hands over what it received.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "file access: the broker's reader of files for the trusted core, which opens each without a link and judges what opened (DEC-7471 item 1)"
)]

use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use confine::{FileIdentity, file_identity};
use neoteletext_formats::detect::{DETECTION_BYTES, Detection, Format, detect};
use neoteletext_formats::t42::T42Variant;

/// The largest channel read from a file: far above a day's recording of a
/// teletext service, which is a few megabytes.
pub const MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
/// The most page files read from one folder: a channel has at most 800
/// display pages, with sub-pages in further files.
const MAX_FILES: usize = 4096;
// DEC-1762: what the broker reads is what the decoder is built to read.
const _: () = assert!(Format::T42(T42Variant::Plain).is_compiled() && Format::Tti.is_compiled());

/// A channel's data as read from a file or a folder, and how far it has
/// been handed to the channel's decoder.
pub struct Source {
    bytes: Vec<u8>,
    sent: usize,
    ended: bool,
}

/// What the loader does next with a channel's data.
pub enum Next<'a> {
    /// The next piece of the data to hand over.
    Data(&'a [u8]),
    /// All of it has been handed over: its end is told, once.
    End,
    /// Nothing more to do.
    Done,
}

/// What the broker answers for every file it does not read for the trusted
/// core, whatever the reason: the same words for a missing file, a secret
/// and a file that is not teletext, so no answer says which (decision 88).
pub const REFUSAL: &str = "not a channel this browser can open";

/// Why the broker did not read or write a file for the trusted core: for
/// the broker's own log alone (DEC-7471 item 4, REQ-7506). What the core
/// is told is [`Refusal::sentence`], one sentence whatever the reason but a
/// font's size (decision 88).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Nothing is at the path, or it cannot be looked at.
    Missing,
    /// Nobody gave it: no grant, declaration or naming (REQ-1698).
    NotGiven,
    /// It is not the file chosen in the dialog for this use.
    NotChosen,
    /// It lies in a place no file is read from or written to (decision 88).
    RefusedPlace,
    /// It is not an ordinary file, or a folder where one is read.
    NotAFile,
    /// It has a second name (REQ-3286 item 4).
    HardLinked,
    /// It is larger than its use reads.
    TooLarge,
    /// The engine does not recognise it as teletext or bookmarks.
    NotTeletext,
    /// It does not start as a picture of the five formats.
    NotAPicture,
    /// It is no script of the page file's own folder by its name.
    NotAScript,
    /// A link at some step of its path refused the open (REQ-3286 item 1).
    Link,
    /// What opened does not lie at the path judged (REQ-3286 item 2).
    OpenedElsewhere,
    /// Another file is at a grant's path, or its folder is not the one
    /// chosen (DEC-1551 item 1, REQ-7503).
    NotTheSameFile,
    /// It could not be opened, read or written.
    Unreadable,
    /// A font for pictures larger than its renderer reads (PAR-35).
    FontTooLarge,
}

impl Refusal {
    /// What the trusted core is told.
    #[must_use]
    pub const fn sentence(self) -> &'static str {
        match self {
            Self::FontTooLarge => FONT_TOO_LARGE,
            _ => REFUSAL,
        }
    }

    /// The reason, in the broker's log.
    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Missing => "nothing is there",
            Self::NotGiven => "nobody gave it",
            Self::NotChosen => "not the file chosen for this",
            Self::RefusedPlace => "a place no file is read from or written to",
            Self::NotAFile => "not an ordinary file or folder",
            Self::HardLinked => "it has a second name (a hard link)",
            Self::TooLarge => "too large",
            Self::NotTeletext => "not teletext",
            Self::NotAPicture => "not a picture",
            Self::NotAScript => "not a script of its page file's folder",
            Self::Link => "a link at some step of its path",
            Self::OpenedElsewhere => "what opened lies at another path",
            Self::NotTheSameFile => "not the same file or folder as was given",
            Self::Unreadable => "it could not be opened, read or written",
            Self::FontTooLarge => "a font larger than its renderer reads",
        }
    }
}

/// Why an open failed: a link where the system says one refused it.
fn open_failure(error: &std::io::Error) -> Refusal {
    #[cfg(unix)]
    if error.raw_os_error() == Some(libc::ELOOP) {
        return Refusal::Link;
    }
    let _ = error;
    Refusal::Unreadable
}

/// The places no file channel is read from (decision 88): every entry
/// beginning with a dot under the home folder, and the folders named, each
/// with all beneath it. The browser's own folders are among them, the only
/// ones the confined trusted core writes, so no link or hard link it makes
/// is read.
pub struct Places {
    home: Option<PathBuf>,
    refused: Vec<PathBuf>,
}

impl Places {
    /// The places beneath `home` and `refused`, each by its canonical path
    /// when it exists, as the paths it is compared with are.
    #[must_use]
    pub fn new(home: Option<PathBuf>, refused: Vec<PathBuf>) -> Self {
        let canonical = |path: PathBuf| path.canonicalize().unwrap_or(path);
        Self { home: home.map(canonical), refused: refused.into_iter().map(canonical).collect() }
    }

    /// Whether a canonical path lies in a refused place.
    #[must_use]
    pub fn refuses(&self, canonical: &Path) -> bool {
        let dot_entry = self.home.as_deref().and_then(|home| canonical.strip_prefix(home).ok()).is_some_and(|inside| {
            inside.components().any(|component| matches!(component, Component::Normal(name) if name.as_encoded_bytes().starts_with(b".")))
        });
        dot_entry || self.refused.iter().any(|place| canonical.starts_with(place))
    }
}

/// A file or a folder opened without following a link anywhere in its
/// path, and where what was opened lies, which is what every rule judges
/// (DEC-7471 item 2, REQ-3286, decision 88): the path looked at a moment
/// before is only what was asked for. A file has one name: a hard link is
/// never read.
pub struct Opened {
    handle: fs::File,
    metadata: fs::Metadata,
    path: PathBuf,
}

impl Opened {
    /// Opens `canonical`, a path without links: a link put at any step of
    /// it since it was resolved refuses the open, on Linux and macOS in the
    /// one call that opens it, on Windows by the path the handle was
    /// resolved by, which must be `canonical` itself. Only a file with one
    /// name or a folder opens: a pipe would hold the broker at its read, and
    /// a device is not a recording.
    ///
    /// # Errors
    /// Why it did not open.
    pub fn open(canonical: &Path) -> Result<Self, Refusal> {
        // Only a look, so that a device is never opened, whose open alone
        // may do something; what opens is judged by its own type below.
        let looked = fs::symlink_metadata(canonical).map_err(|_| Refusal::Missing)?;
        if looked.file_type().is_symlink() {
            return Err(Refusal::Link);
        }
        if !(looked.is_file() || looked.is_dir()) {
            return Err(Refusal::NotAFile);
        }
        let handle = open_without_links(canonical).map_err(|error| open_failure(&error))?;
        // What opened must lie at the path asked for (REQ-3286 item 2).
        let path = confine::opened_path(&handle).map_err(|_| Refusal::Unreadable)?;
        if path != canonical {
            return Err(Refusal::OpenedElsewhere);
        }
        let metadata = handle.metadata().map_err(|_| Refusal::Unreadable)?;
        if metadata.file_type().is_symlink() {
            return Err(Refusal::Link);
        }
        if !(metadata.is_file() || metadata.is_dir()) {
            return Err(Refusal::NotAFile);
        }
        // A file with a second name may be one from a refused place, linked
        // into a chosen folder (REQ-3286 item 4).
        if metadata.is_file() && confine::file_links(&handle).map_err(|_| Refusal::Unreadable)? != 1 {
            return Err(Refusal::HardLinked);
        }
        Ok(Self { handle, metadata, path })
    }

    /// Where the file or folder opened lies.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether a folder was opened.
    #[must_use]
    pub fn is_folder(&self) -> bool {
        self.metadata.is_dir()
    }

    /// Its identity, from what was opened.
    #[must_use]
    pub fn identity(&self) -> Option<FileIdentity> {
        file_identity(&self.handle).ok()
    }

    /// The file `name` in this folder, created or opened to write and not
    /// yet truncated, when `name` is one step, nothing in its place is a
    /// link, and what opened is a file with one name lying in this folder
    /// (REQ-7503 items 3 and 4): nothing swapped into the folder's path
    /// since it was opened redirects the write.
    ///
    /// # Errors
    /// Why it was not made or opened.
    pub fn create_in(&self, name: &std::ffi::OsStr) -> Result<fs::File, Refusal> {
        let mut steps = Path::new(name).components();
        if !self.is_folder() || !matches!((steps.next(), steps.next()), (Some(Component::Normal(_)), None)) {
            return Err(Refusal::NotAFile);
        }
        #[cfg(unix)]
        let file = confine::create_in(&self.handle, name).map_err(|error| open_failure(&error))?;
        // A reparse point at the name is opened as itself and refused by its
        // type below; the handle's own path shows anything else.
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::OpenOptionsExt as _;
            let mut options = fs::OpenOptions::new();
            options.write(true).create(true).custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
            let file = options.open(self.path.join(name)).map_err(|error| open_failure(&error))?;
            if confine::opened_path(&file).map_err(|_| Refusal::Unreadable)? != self.path.join(name) {
                return Err(Refusal::OpenedElsewhere);
            }
            file
        };
        let metadata = file.metadata().map_err(|_| Refusal::Unreadable)?;
        if metadata.file_type().is_symlink() {
            return Err(Refusal::Link);
        }
        if !metadata.is_file() {
            return Err(Refusal::NotAFile);
        }
        if confine::file_links(&file).map_err(|_| Refusal::Unreadable)? != 1 {
            return Err(Refusal::HardLinked);
        }
        Ok(file)
    }

    /// The names in the folder opened: of the descriptor itself on Linux,
    /// whose link in `/proc` leads to that folder whatever was put at its
    /// path since; of its path elsewhere, each file then judged as it is
    /// opened.
    fn names(&self) -> Option<fs::ReadDir> {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd as _;
            fs::read_dir(format!("/proc/self/fd/{}", self.handle.as_raw_fd())).ok()
        }
        #[cfg(not(target_os = "linux"))]
        {
            fs::read_dir(&self.path).ok()
        }
    }
}

/// Opens a path without following a link at any step of it (DEC-7471
/// item 2).
#[cfg(unix)]
fn open_without_links(canonical: &Path) -> std::io::Result<fs::File> {
    confine::open_without_links(canonical, confine::Opening::File)
}

/// Opens a path, a reparse point (a link or a junction) at its last step
/// as itself, then refused by its type; one at an earlier step is followed,
/// and caught by the handle's own path, which the rules judge (TODO-1278
/// item 1, decision 88). A folder opens on Windows only with backup
/// semantics, which a file allows too.
#[cfg(windows)]
fn open_without_links(canonical: &Path) -> std::io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt as _;
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
    let mut options = fs::OpenOptions::new();
    options.read(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    options.open(canonical)
}

/// Opens the file at `canonical` for its bytes, when what opened is a file
/// at that very path, in no refused place.
fn open_file(canonical: &Path, places: &Places) -> Result<Opened, Refusal> {
    if places.refuses(canonical) {
        return Err(Refusal::RefusedPlace);
    }
    let opened = Opened::open(canonical)?;
    if opened.is_folder() {
        return Err(Refusal::NotAFile);
    }
    if places.refuses(&opened.path) {
        return Err(Refusal::RefusedPlace);
    }
    Ok(opened)
}

/// Whether the engine recognises the bytes as teletext in a format the
/// browser opens, T42 or TTI (requirement 2.1, decision 88, DEC-1762).
fn teletext(bytes: &[u8]) -> bool {
    let prefix = bytes.get(..DETECTION_BYTES).unwrap_or(bytes);
    matches!(detect(prefix, prefix.len() == bytes.len()), Detection::Found { format: Format::T42(_) | Format::Tti, .. })
}

/// Whether the bytes are a bookmarks file the trusted core may import:
/// another browser's (decision 71) or this browser's own.
fn bookmarks(bytes: &[u8]) -> bool {
    protocol::decoder::is_netscape_bookmarks(bytes) || crate::bookmarks::is_bookmarks_file(bytes)
}

/// The signatures of the five picture formats the engine's converter reads
/// (its DEC-2114), each at its offset: PNG (ISO/IEC 15948 clause 5.2),
/// JPEG's start of image and next marker (ITU-T T.81 Annex B), GIF's two
/// versions, BMP's file header, and WebP's RIFF form type at byte 8.
const PICTURE_SIGNATURES: [(usize, &[u8]); 6] = [(0, b"\x89PNG\r\n\x1a\n"), (0, &[0xFF, 0xD8, 0xFF]), (0, b"GIF87a"), (0, b"GIF89a"), (0, b"BM"), (8, b"WEBP")];
/// A WebP file starts as a RIFF file (RFC 9649 section 2.4).
const RIFF: &[u8] = b"RIFF";

/// Whether the bytes start as one of the five picture formats: only a
/// filter before a confined decoder reads them, which decides.
fn picture(bytes: &[u8]) -> bool {
    PICTURE_SIGNATURES.iter().any(|&(at, signature)| {
        let starts = bytes.get(at..).is_some_and(|rest| rest.starts_with(signature));
        starts && (at == 0 || bytes.starts_with(RIFF))
    })
}

/// A picture the user chose to convert (`docs/picture-tools.md`), read as a
/// file channel is: nothing in a refused place, nothing through a link, at
/// most the engine converter's own bound, and only when it starts as one of
/// its five formats.
///
/// # Errors
/// Why it was not read.
pub fn read_picture(canonical: &Path, places: &Places) -> Result<Vec<u8>, Refusal> {
    let most = u64::try_from(protocol::picture::MAX_PICTURE_FILE).unwrap_or(MAX_SOURCE_BYTES);
    let opened = open_file(canonical, places)?;
    if opened.metadata.len() > most {
        return Err(Refusal::TooLarge);
    }
    let (bytes, _) = read_opened(opened, most)?;
    if picture(&bytes) { Ok(bytes) } else { Err(Refusal::NotAPicture) }
}

/// A font for pictures the user chose (renderer parity PAR-35), read as a
/// file channel is, nothing in a refused place and nothing through a link,
/// and only when it is at most `most` bytes, which is checked before it is
/// read: the decoders parse it with their renderers' bounded parsers.
///
/// # Errors
/// [`Refusal::FontTooLarge`] for a file over `most`, else why it was not
/// read.
pub fn read_font(canonical: &Path, places: &Places, most: usize) -> Result<Vec<u8>, Refusal> {
    let most = u64::try_from(most).unwrap_or(MAX_SOURCE_BYTES);
    let opened = open_file(canonical, places)?;
    if opened.metadata.len() > most {
        return Err(Refusal::FontTooLarge);
    }
    // One byte more than the bound is read, so that a file grown since its
    // length was looked at is refused, not cut short.
    let (bytes, _) = read_opened(opened, most.saturating_add(1))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > most { Err(Refusal::FontTooLarge) } else { Ok(bytes) }
}

/// Why a font for pictures was refused before it was read: it is larger
/// than its renderer reads (renderer parity PAR-35).
pub const FONT_TOO_LARGE: &str = "the font file is larger than the renderer reads";

/// A file's bytes, at most `room` of them, when the file may be read, and
/// its identity, from the descriptor they were read through.
fn read_file(canonical: &Path, places: &Places, room: u64) -> Result<(Vec<u8>, FileIdentity), Refusal> {
    read_opened(open_file(canonical, places)?, room)
}

/// The bytes of a file opened, at most `room` of them, and its identity.
fn read_opened(opened: Opened, room: u64) -> Result<(Vec<u8>, FileIdentity), Refusal> {
    let identity = opened.identity().ok_or(Refusal::Unreadable)?;
    let mut bytes = Vec::new();
    opened.handle.take(room).read_to_end(&mut bytes).map_err(|_| Refusal::Unreadable)?;
    Ok((bytes, identity))
}

/// The longest script read from a file's folder: a script's own bound
/// (the script API's specification's `MAX_SCRIPT_BYTES`, the engine's).
const MAX_SCRIPT_FILE_BYTES: u64 = neoteletext_core::consts::MAX_SCRIPT_BYTES as u64;

/// What every script file opens with, at its first byte: its manifest's
/// opening (the script API's specification section 3.1), without which the
/// decoder's manifest reader refuses the script whole.
pub const SCRIPT_OPENING: &[u8] = b"/*! nt";

/// The script `name` of the page file or folder at `given`, a canonical
/// path that was given to the browser (the script API's specification
/// section 12.7; DEC-7315 version 2): the file of that name directly in
/// the page file's own folder, and nothing else. The name is a script
/// name as the engine parses it, which has no separator and no dot but
/// its ending, so that no spelling of it reaches another folder; the file
/// is an ordinary file, never a symbolic link nor one with a second hard
/// link (as no file the broker reads is), in no refused place, and at
/// most a script's length.
///
/// What opens at `given` must be the file or folder `granted` names, the
/// identity its grant took when it was read (REQ-1698 item 1, REQ-3286),
/// as for a channel's read: a stick mounted later at a grant's path, or a
/// folder deleted and made again, is not what was given. And what is read
/// must be a script, opening with [`SCRIPT_OPENING`]: the broker reads the
/// trusted core nothing but teletext, a bookmarks file or a script
/// (decision 88), so a compromised core cannot read any other `.js` file
/// through a grant (finding P05-2 of the security review of 3 December
/// 2026, TODO-7595 section 1).
///
/// # Errors
/// Why it was not read: [`Refusal::NotTheSameFile`] when what opens at
/// `given` is not the file or folder granted.
pub fn read_script(given: &Path, name: &str, places: &Places, granted: FileIdentity) -> Result<Vec<u8>, Refusal> {
    let parsed = neoteletext_core::types::ScriptName::parse(name.as_bytes()).ok_or(Refusal::NotAScript)?;
    let name = core::str::from_utf8(parsed.as_bytes()).map_err(|_| Refusal::NotAScript)?;
    // Judged by what opens at the path given, which must be what was granted.
    let opened = Opened::open(given)?;
    if opened.identity() != Some(granted) {
        return Err(Refusal::NotTheSameFile);
    }
    let folder = if opened.is_folder() { given } else { given.parent().ok_or(Refusal::NotAScript)? };
    let path = folder.join(name);
    // The name is one component: what it makes lies in the folder itself.
    if path.parent() != Some(folder) || path.file_name().and_then(|made| made.to_str()) != Some(name) {
        return Err(Refusal::NotAScript);
    }
    let script = open_file(&path, places)?;
    let metadata = &script.metadata;
    if metadata.len() == 0 {
        return Err(Refusal::NotAScript);
    }
    if metadata.len() > MAX_SCRIPT_FILE_BYTES {
        return Err(Refusal::TooLarge);
    }
    // One byte past the bound is read, so that a file that grew since it
    // was measured is refused and not cut.
    let (bytes, _) = read_opened(script, MAX_SCRIPT_FILE_BYTES.saturating_add(1))?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_SCRIPT_FILE_BYTES {
        return Err(Refusal::TooLarge);
    }
    if !bytes.starts_with(SCRIPT_OPENING) {
        return Err(Refusal::NotAScript);
    }
    Ok(bytes)
}

impl Source {
    /// Reads a file, or a folder's files in name order, up to the limit,
    /// for the trusted core (decision 88): nothing in a refused place,
    /// nothing through a link, and only what the engine recognises as
    /// teletext, or a bookmarks file. A folder's other files are left out;
    /// a folder with none that is teletext is refused.
    ///
    /// # Errors
    /// Why it was not read.
    ///
    /// The broker reads a canonical path with [`Source::read_as`]; this is
    /// the tests' way in, which the trusted core's own tests share.
    pub fn read(path: &Path, places: &Places) -> Result<Self, Refusal> {
        let canonical = path.canonicalize().map_err(|_| Refusal::Missing)?;
        Self::read_as(&canonical, places, None).map(|(source, _)| source)
    }

    /// As [`Source::read`], for a canonical path: and when `expected` names a
    /// grant's file, only that file (DEC-1551 item 1). With what was read,
    /// the file's or folder's identity, from what was opened, for its grant.
    ///
    /// # Errors
    /// Why it was not read.
    pub fn read_as(canonical: &Path, places: &Places, expected: Option<FileIdentity>) -> Result<(Self, FileIdentity), Refusal> {
        if places.refuses(canonical) {
            return Err(Refusal::RefusedPlace);
        }
        Self::read_opened(Opened::open(canonical)?, places, expected)
    }

    /// As [`Source::read_as`], for what was opened, judged by where it lies
    /// (DEC-7471 item 2): the broker decides whether it was given by that
    /// same path before this reads it.
    ///
    /// # Errors
    /// Why it was not read.
    pub fn read_opened(opened: Opened, places: &Places, expected: Option<FileIdentity>) -> Result<(Self, FileIdentity), Refusal> {
        if places.refuses(&opened.path) {
            return Err(Refusal::RefusedPlace);
        }
        let identity = opened.identity().ok_or(Refusal::Unreadable)?;
        if expected.is_some_and(|expected| expected != identity) {
            return Err(Refusal::NotTheSameFile);
        }
        if !opened.is_folder() {
            if opened.metadata.len() > MAX_SOURCE_BYTES {
                return Err(Refusal::TooLarge);
            }
            let (bytes, _) = read_opened(opened, MAX_SOURCE_BYTES)?;
            if !(teletext(&bytes) || bookmarks(&bytes)) {
                return Err(Refusal::NotTeletext);
            }
            return Ok((Self::from_bytes(bytes), identity));
        }
        let mut names: Vec<_> = opened
            .names()
            .ok_or(Refusal::Unreadable)?
            .filter_map(Result::ok)
            // The entry's own type: a link is never followed.
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .map(|entry| entry.file_name())
            .take(MAX_FILES)
            .collect();
        names.sort();
        let mut bytes = Vec::new();
        for name in names {
            let room = MAX_SOURCE_BYTES.saturating_sub(bytes.len() as u64);
            let Some((file, _)) = read_file(&opened.path.join(name), places, room).ok().filter(|(file, _)| teletext(file)) else { continue };
            bytes.extend(file);
            // Page files end their last line; a missing end of line
            // would join two files' lines.
            bytes.push(b'\n');
        }
        if bytes.is_empty() {
            return Err(Refusal::NotTeletext);
        }
        Ok((Self::from_bytes(bytes), identity))
    }

    /// The channel's bytes, for the broker to send the core (decision 56).
    #[must_use]
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// A channel of these bytes, written by the trusted core itself: the
    /// start page.
    #[must_use]
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self { bytes, sent: 0, ended: false }
    }

    /// A channel with no data, for addresses that cannot be read yet.
    #[must_use]
    pub fn empty() -> Self {
        Self { bytes: Vec::new(), sent: 0, ended: true }
    }

    /// Starts again from the first byte, for a new decoder: the file itself
    /// is what its last decoder was given. A channel with no data stays
    /// ended, so a web channel's decoder is never told its data ended.
    pub fn rewind(&mut self) {
        self.sent = 0;
        self.ended = self.ended && self.bytes.is_empty();
    }

    /// Whether [`Source::next`] has anything left to give.
    #[must_use]
    pub fn has_more(&self) -> bool {
        self.sent < self.bytes.len() || !self.ended
    }

    /// The next piece of at most `size` bytes, then the end, then nothing.
    pub fn next(&mut self, size: usize) -> Next<'_> {
        if self.sent < self.bytes.len() {
            let start = self.sent;
            self.sent = start.saturating_add(size).min(self.bytes.len());
            return Next::Data(self.bytes.get(start..self.sent).unwrap_or_default());
        }
        if self.ended {
            return Next::Done;
        }
        self.ended = true;
        Next::End
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::arithmetic_side_effects, reason = "a test")]
    use super::*;

    #[test]
    fn data_comes_in_pieces_then_ends_once() {
        let mut source = Source { bytes: vec![1, 2, 3, 4, 5], sent: 0, ended: false };
        assert!(matches!(source.next(2), Next::Data([1, 2])));
        assert!(matches!(source.next(2), Next::Data([3, 4])));
        assert!(matches!(source.next(2), Next::Data([5])));
        assert!(matches!(source.next(2), Next::End));
        assert!(matches!(source.next(2), Next::Done));
        assert!(matches!(Source::empty().next(2), Next::Done));
    }

    /// Renderer parity PAR-35: a font file at its bound is read whole; one
    /// byte over is refused by its length before any of it is read; a
    /// folder is no font.
    #[test]
    fn a_font_is_read_within_its_bound_and_refused_over_it() {
        const BOUND: usize = 64;
        let folder = std::env::temp_dir().join(format!("neoteletext-source-font-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        // Read by its canonical path, as the broker reads a chosen file.
        let folder = folder.canonicalize().unwrap();
        let places = Places::new(None, Vec::new());
        let (at_bound, over) = (folder.join("at.regisfont"), folder.join("over.regisfont"));
        fs::write(&at_bound, vec![b'#'; BOUND]).unwrap();
        fs::write(&over, vec![b'#'; BOUND + 1]).unwrap();
        assert_eq!(read_font(&at_bound, &places, BOUND).map(|bytes| bytes.len()), Ok(BOUND));
        assert_eq!(read_font(&over, &places, BOUND).map_err(Refusal::sentence), Err(FONT_TOO_LARGE));
        assert_eq!(read_font(&folder, &places, BOUND).map_err(Refusal::sentence), Err(REFUSAL));
        fs::remove_dir_all(&folder).unwrap();
    }

    /// DEC-1762: a new decoder is given the file from its start, however
    /// much the last one had, and a channel with no data gives nothing.
    #[test]
    fn a_rewound_source_gives_everything_again() {
        let mut source = Source::from_bytes(vec![1, 2, 3]);
        assert!(matches!(source.next(2), Next::Data([1, 2])));
        source.rewind();
        assert!(matches!(source.next(3), Next::Data([1, 2, 3])));
        assert!(matches!(source.next(3), Next::End));
        source.rewind();
        assert!(source.has_more());
        assert!(matches!(source.next(3), Next::Data([1, 2, 3])));
        let mut empty = Source::empty();
        empty.rewind();
        assert!(!empty.has_more());
    }

    /// `bytes` bytes that look like no packet, as a recording's other
    /// contents do: zeros would read as packets whose addresses decode.
    fn noise(bytes: usize) -> Vec<u8> {
        (0..bytes)
            .scan(0x2F_u32, |state, _| {
                *state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                Some(state.to_be_bytes()[0])
            })
            .collect()
    }

    /// `count` records of `unit` bytes each holding, at `at`, a packet
    /// address that decodes: Hamming 8/4 of 0 twice, magazine 8, row 0.
    fn with_addresses(count: usize, unit: usize, at: usize) -> Vec<u8> {
        const ADDRESS: [u8; 2] = [0x15, 0x15];
        let mut bytes = noise(count * unit);
        for record in bytes.chunks_exact_mut(unit) {
            record[at..at + ADDRESS.len()].copy_from_slice(&ADDRESS);
        }
        bytes
    }

    /// DEC-1762: the formats the engine's `detect` knows beyond T42 and TTI
    /// are refused as anything else that is not teletext is. On the code
    /// before, the first two were read: the broker asked only whether the
    /// decoder was built with the format.
    #[test]
    fn only_t42_and_tti_are_channels() {
        /// An MPEG-2 transport stream's packet, and the byte that starts it.
        const TS_PACKET: usize = 188;
        const TS_SYNC: u8 = 0x47;
        /// A Linux sliced VBI record: its service, line and reserved words,
        /// then its data.
        const SLICED_RECORD: usize = 64;
        const SLICED_HEADER: usize = 16;
        /// `V4L2_SLICED_TELETEXT_B`, the service word of a teletext record.
        const SLICED_TELETEXT: [u8; 4] = [1, 0, 0, 0];
        let refused = |name: &str, bytes: &[u8]| {
            let folder = std::env::temp_dir().join(format!("neoteletext-source-formats-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&folder);
            fs::create_dir_all(&folder).unwrap();
            let file = folder.join(name);
            fs::write(&file, bytes).unwrap();
            let refused = Source::read(&file, &Places::new(None, Vec::new())).err();
            fs::remove_dir_all(&folder).unwrap();
            refused.map(Refusal::sentence) == Some(REFUSAL)
        };
        let mut transport = noise(TS_PACKET * 8);
        transport.iter_mut().step_by(TS_PACKET).for_each(|byte| *byte = TS_SYNC);
        assert!(refused("recording.ts", &transport), "a transport stream");
        let mut sliced = with_addresses(300, SLICED_RECORD, SLICED_HEADER);
        for record in sliced.as_chunks_mut::<SLICED_RECORD>().0 {
            record[..SLICED_TELETEXT.len()].copy_from_slice(&SLICED_TELETEXT);
        }
        assert!(refused("recording.vbi", &sliced), "sliced records");
        assert!(!refused("recording.t42", &with_addresses(300, 42, 0)), "T42");
        assert!(!refused("page.tti", b"PN,10000\nOL,1,A\n"), "TTI");
    }

    #[test]
    fn a_missing_file_is_refused() {
        assert_eq!(Source::read(Path::new("/nonexistent/teletext.t42"), &Places::new(None, Vec::new())).err(), Some(Refusal::Missing));
        assert_eq!(Refusal::Missing.sentence(), REFUSAL, "in the same words as every refusal");
    }

    /// Only a file or a folder is a channel: a socket, like a pipe or a
    /// device, is refused before it is opened, so it can hold nothing up.
    /// Before this, the trusted core opened whatever the path named.
    #[cfg(unix)]
    #[test]
    fn a_socket_or_pipe_is_not_a_channel() {
        let folder = std::env::temp_dir().join(format!("neoteletext-source-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let socket = folder.join("teletext.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        fs::write(folder.join("100.tti"), b"PN,10000\n").unwrap();
        let places = Places::new(None, Vec::new());
        assert_eq!(Source::read(&socket, &places).err(), Some(Refusal::NotAFile));
        assert!(Source::read(&folder, &places).is_ok(), "the folder itself is a channel, with the socket skipped");
        fs::remove_dir_all(&folder).unwrap();
    }

    /// DEC-1551 item 1: a grant is of the file, not its path. A file put at
    /// the path since is refused, by what was opened, not what was looked
    /// at; so is a folder.
    #[test]
    fn a_grant_is_of_the_file_and_not_of_its_path() {
        let folder = std::env::temp_dir().join(format!("neoteletext-source-grant-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("pages")).unwrap();
        let folder = folder.canonicalize().unwrap();
        let places = Places::new(None, Vec::new());
        let file = folder.join("100.tti");
        fs::write(&file, b"PN,10000\n").unwrap();
        fs::write(folder.join("pages/100.tti"), b"PN,10000\n").unwrap();
        let (_, identity) = Source::read_as(&file, &places, None).unwrap();
        assert!(Source::read_as(&file, &places, Some(identity)).is_ok());
        let (_, of_folder) = Source::read_as(&folder.join("pages"), &places, None).unwrap();
        assert!(Source::read_as(&folder.join("pages"), &places, Some(of_folder)).is_ok());
        assert_eq!(Source::read_as(&folder.join("pages"), &places, Some(identity)).err(), Some(Refusal::NotTheSameFile));
        fs::remove_file(&file).unwrap();
        fs::write(folder.join("other"), b"PN,10000\n").unwrap();
        fs::write(&file, b"PN,10000\n").unwrap();
        assert_eq!(Source::read_as(&file, &places, Some(identity)).err(), Some(Refusal::NotTheSameFile), "another file at its path");
        fs::remove_dir_all(&folder).unwrap();
    }

    /// Decision 88: a link at any step of the path is not followed by the
    /// open itself, so a folder swapped for a link after the path was
    /// resolved is not read through.
    #[cfg(unix)]
    #[test]
    fn a_link_inside_the_path_refuses_the_open() {
        let folder = std::env::temp_dir().join(format!("neoteletext-source-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("real")).unwrap();
        fs::write(folder.join("real/100.tti"), b"PN,10000\n").unwrap();
        std::os::unix::fs::symlink(folder.join("real"), folder.join("linked")).unwrap();
        let folder = folder.canonicalize().unwrap();
        assert!(Opened::open(&folder.join("real/100.tti")).is_ok());
        assert!(Opened::open(&folder.join("linked/100.tti")).is_err());
        fs::remove_dir_all(&folder).unwrap();
    }

    /// TODO-1278 item 1, decision 88: on Windows a folder of the path
    /// swapped for a junction after the path was resolved is not read
    /// through, though only the last step is opened as a reparse point.
    /// On the code before, the open followed the junction and read the file
    /// it led to.
    #[cfg(windows)]
    #[test]
    fn a_junction_inside_the_path_refuses_the_open() {
        let folder = std::env::temp_dir().join(format!("neoteletext-source-junction-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("real")).unwrap();
        fs::create_dir_all(folder.join("elsewhere")).unwrap();
        fs::write(folder.join("real/100.tti"), b"PN,10000\n").unwrap();
        fs::write(folder.join("elsewhere/100.tti"), b"PN,10000\n").unwrap();
        let folder = folder.canonicalize().unwrap();
        let resolved = folder.join("real/100.tti").canonicalize().unwrap();
        assert!(Opened::open(&resolved).is_ok_and(|opened| opened.path() == resolved));
        // The folder is swapped for a junction to another after it was
        // resolved: `mklink /J` makes one without an administrator.
        fs::rename(folder.join("real"), folder.join("moved")).unwrap();
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(folder.join("real")).arg(folder.join("elsewhere")).output().unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        assert!(Opened::open(&resolved).is_ok_and(|opened| opened.path() != resolved), "the handle says it went through the junction");
        assert!(Source::read_as(&resolved, &Places::new(None, Vec::new()), None).is_err(), "read through the junction");
        let _ = fs::remove_dir(folder.join("real"));
        fs::remove_dir_all(&folder).unwrap();
    }
    /// The script API's specification section 12.7 and DEC-7315 version 2
    /// (TODO-7304 step 6): a page file's script is the file of that name
    /// in the page file's own folder; a name that reaches outside the
    /// folder by any spelling, a link, a second hard link, a folder, an
    /// empty file and a file longer than a script are each refused.
    #[cfg(unix)]
    #[test]
    fn a_files_script_is_read_from_its_own_folder_by_its_name_and_nothing_else() {
        let root = std::env::temp_dir().join(format!("neoteletext-script-read-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let folder = root.join("channel");
        fs::create_dir_all(folder.join("sub")).unwrap();
        let root = root.canonicalize().unwrap();
        let folder = root.join("channel");
        let page = folder.join("101.tti");
        fs::write(&page, b"PN,10100\nJS,own.js\nOL,1,PAGE\n").unwrap();
        fs::write(folder.join("own.js"), b"/*! nt {\"api\":1} */").unwrap();
        fs::write(root.join("outside.js"), b"outside").unwrap();
        fs::write(folder.join("sub").join("inner.js"), b"inner").unwrap();
        fs::write(folder.join("empty.js"), b"").unwrap();
        fs::write(folder.join("long.js"), vec![b' '; neoteletext_core::consts::MAX_SCRIPT_BYTES + 1]).unwrap();
        let mut most = SCRIPT_OPENING.to_vec();
        most.resize(neoteletext_core::consts::MAX_SCRIPT_BYTES, b' ');
        fs::write(folder.join("most.js"), most).unwrap();
        fs::create_dir(folder.join("folder.js")).unwrap();
        std::os::unix::fs::symlink(root.join("outside.js"), folder.join("link.js")).unwrap();
        fs::hard_link(root.join("outside.js"), folder.join("hard.js")).unwrap();
        let places = Places::new(None, Vec::new());
        let granted = |path: &Path| Opened::open(path).unwrap().identity().unwrap();
        let (page_granted, folder_granted) = (granted(&page), granted(&folder));
        let read_script =
            |given: &Path, name: &str, places: &Places| read_script(given, name, places, if given == folder.as_path() { folder_granted } else { page_granted });
        assert_eq!(read_script(&page, "own.js", &places).unwrap(), b"/*! nt {\"api\":1} */");
        assert_eq!(read_script(&folder, "own.js", &places).unwrap().len(), 19, "a folder that was given is its own folder");
        assert_eq!(read_script(&page, "most.js", &places).unwrap().len(), neoteletext_core::consts::MAX_SCRIPT_BYTES);
        let outside = [
            "../outside.js",
            "..\\outside.js",
            "./own.js",
            "sub/inner.js",
            "sub\\inner.js",
            "/etc/passwd",
            "..",
            ".",
            "",
            ".js",
            "own",
            "own.JS",
            "own.js/",
            "own.js/..",
            "own.js\0",
            "own.js ",
            " own.js",
            "%2e%2e/outside.js",
            "..%2foutside.js",
            "own.js?x",
            "own.js#x",
            "file:///etc/passwd",
            "\u{2025}/outside.js",
            "o\u{0308}wn.js",
        ];
        for name in outside {
            assert_eq!(read_script(&page, name, &places).map_err(Refusal::sentence), Err(REFUSAL), "{name:?}");
        }
        for name in ["link.js", "hard.js", "folder.js", "empty.js", "long.js", "absent.js", "outside.js", "inner.js"] {
            assert_eq!(read_script(&page, name, &places).map_err(Refusal::sentence), Err(REFUSAL), "{name}");
        }
        // A refused place refuses its scripts too.
        let refusing = Places::new(None, vec![folder.clone()]);
        assert_eq!(read_script(&page, "own.js", &refusing), Err(Refusal::RefusedPlace));
        let _ = fs::remove_dir_all(&root);
    }
}
