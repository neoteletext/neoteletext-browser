//! The files the broker may read for the trusted core, kept between runs
//! (DEC-1551 item 1, REQ-1698), and the file that keeps them, `grants.txt`.
//! It lives in a folder of the broker's own, beside the settings and never
//! in them: the settings folder is the one place the confined trusted core
//! writes, so a grant kept there would be its own to write. A compromised
//! core must not be able to give itself a file.
//!
//! The file is the user's own, and is still read as strictly as any kept
//! file: its lines are bounded, each must be whole, and one that breaks a
//! rule is dropped. A path may hold any character, so it is written in
//! hexadecimal, and no line is ever split by what a path holds.
//!
//! Grants are bounded in number and in time (DEC-7471 item 5, REQ-7507):
//! at most [`MAX_GRANTS`], and a grant not used to read its file for
//! [`GRANT_UNUSED_EXPIRY`] is dropped, so that a file opened once does not
//! stay readable by a compromised core for ever.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: the broker's grants file, in its own folder (DEC-7471 item 1)")]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use confine::FileIdentity;

use crate::private_file::write_whole;

/// The most grants kept: a viewer's files over years, now bounded in time
/// too by [`GRANT_UNUSED_EXPIRY`]. The one used longest ago goes first.
pub const MAX_GRANTS: usize = 4096;
/// Seconds in a day.
const SECONDS_PER_DAY: u64 = 24 * 60 * 60;
/// How long a grant not used to read its file is kept, in seconds: 90 days
/// (REQ-7507, proposed 23 November 2026). Long enough that a file in the
/// viewer's history or bookmarks opened every few weeks keeps opening;
/// short enough that a file opened once months ago is no longer readable
/// by a compromised core. A file whose grant expired opens again as soon
/// as the viewer gives it again.
pub const GRANT_UNUSED_EXPIRY: u64 = 90 * SECONDS_PER_DAY;
/// The longest path a grant names: `confine::broker::MAX_TEXT`, what the
/// broker's own wire carries.
const MAX_PATH: usize = confine::broker::MAX_TEXT;
/// The longest file: every grant at its longest, and the folder last chosen.
/// The 64 bytes of a line beside its path are its word and four numbers in
/// hexadecimal, each at most 32 digits with its space, which a grant's
/// line never passes: three of them at most 16 digits, one at most 32.
const MAX_FILE: u64 = (MAX_GRANTS as u64 + 2) * (2 * MAX_PATH as u64 + 96);
/// The file as written since grants record when they were last used.
const HEADER: &str = "neoteletext-grants 2";
/// The file as written before: its grants are read as used when read, so
/// that they expire [`GRANT_UNUSED_EXPIRY`] later (REQ-7507).
const HEADER_UNDATED: &str = "neoteletext-grants 1";
const FILE_NAME: &str = "grants.txt";
const TEMPORARY_NAME: &str = "grants.txt.new";
const LAST_FOLDER: &str = "folder";
const GRANT: &str = "grant";
/// The folder the broker keeps its files in, beside the settings folder: a
/// sibling, so that the core's one writable folder does not hold it.
const FOLDER_SUFFIX: &str = "-broker";

/// A file the user chose, or that was read once for them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Grant {
    /// Its canonical path.
    pub path: PathBuf,
    /// What it was when granted: a file put at the path since is not it.
    pub identity: FileIdentity,
    /// When it was last used to read its file, in seconds since 1970 (UTC).
    pub used: u64,
}

/// The grants and the folder the chooser last chose.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Grants {
    /// The one used longest ago first.
    grants: Vec<Grant>,
    /// Where the chooser starts (DEC-1549 item 1).
    pub last_folder: Option<PathBuf>,
}

/// The folder the broker keeps its files in, for the settings folder
/// `settings`.
#[must_use]
pub fn folder(settings: &Path) -> Option<PathBuf> {
    let name = settings.file_name()?;
    let mut name = name.to_os_string();
    name.push(FOLDER_SUFFIX);
    settings.parent().map(|parent| parent.join(name))
}

fn hexadecimal(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    (text.len() <= MAX_PATH).then(|| {
        let mut digits = String::with_capacity(text.len().saturating_mul(2));
        for byte in text.bytes() {
            let _ = write!(digits, "{byte:02x}");
        }
        digits
    })
}

fn path_from(digits: &str) -> Option<PathBuf> {
    if digits.len() > MAX_PATH.saturating_mul(2) || !digits.len().is_multiple_of(2) {
        return None;
    }
    let bytes: Option<Vec<u8>> = digits.as_bytes().chunks(2).map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()).collect();
    let path = PathBuf::from(String::from_utf8(bytes?).ok()?);
    path.is_absolute().then_some(path)
}

/// A file's identity from its three fields in hexadecimal.
fn identity(volume: &str, file: &str, born: &str) -> Option<FileIdentity> {
    Some(FileIdentity { volume: u64::from_str_radix(volume, 16).ok()?, file: u64::from_str_radix(file, 16).ok()?, born: u128::from_str_radix(born, 16).ok()? })
}

/// The time now in seconds since 1970 (UTC), as grants are dated: 0 for a
/// clock set before it, which then dates no grant later than any other.
#[must_use]
pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

impl Grants {
    /// The grant of `path`, its canonical path.
    #[must_use]
    pub fn find(&self, path: &Path) -> Option<&Grant> {
        self.grants.iter().find(|grant| grant.path == path)
    }

    /// Grants `path` afresh, as the newest, in place of any grant it had.
    pub fn record(&mut self, grant: Grant) {
        self.grants.retain(|kept| kept.path != grant.path);
        self.grants.push(grant);
        let excess = self.grants.len().saturating_sub(MAX_GRANTS);
        self.grants.drain(..excess);
    }

    /// The grant of `path` was used at `now` to read its file: it is renewed,
    /// and becomes the newest. Whether there was one.
    pub fn used(&mut self, path: &Path, now: u64) -> bool {
        let Some(found) = self.grants.iter().position(|grant| grant.path == path) else { return false };
        let mut grant = self.grants.remove(found);
        grant.used = now;
        self.grants.push(grant);
        true
    }

    /// Drops every grant not used within [`GRANT_UNUSED_EXPIRY`] of `now`,
    /// and dates at `now` any dated after it, as a clock set back would
    /// leave them, so that none outlives the expiry from now. Whether any
    /// was dropped.
    pub fn expire(&mut self, now: u64) -> bool {
        let before = self.grants.len();
        for grant in &mut self.grants {
            grant.used = grant.used.min(now);
        }
        self.grants.retain(|grant| now.saturating_sub(grant.used) < GRANT_UNUSED_EXPIRY);
        self.grants.len() != before
    }

    /// How many there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.grants.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.grants.is_empty()
    }

    /// The file's text. A path that is not text, or is longer than a path
    /// may be, cannot be named on the broker's wire and is left out.
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut text = format!("{HEADER}\n");
        if let Some(folder) = self.last_folder.as_deref().and_then(hexadecimal) {
            let _ = writeln!(text, "{LAST_FOLDER} {folder}");
        }
        for grant in &self.grants {
            if let Some(path) = hexadecimal(&grant.path) {
                let _ = writeln!(text, "{GRANT} {:x} {:x} {:x} {:x} {path}", grant.identity.volume, grant.identity.file, grant.identity.born, grant.used);
            }
        }
        text
    }

    /// Reads a file's text at `now`, in seconds since 1970, strictly:
    /// anything not begun by a header is no grants at all, a line that
    /// breaks a rule is dropped and counted, and a grant expired at `now` is
    /// dropped. The file as written before grants were dated is read with
    /// each grant used at `now` (REQ-7507). More grants than [`MAX_GRANTS`]
    /// is no error: the newest are kept.
    #[must_use]
    pub fn parse(text: &str, now: u64) -> (Self, usize) {
        let mut lines = text.lines();
        let dated = match lines.next() {
            Some(HEADER) => true,
            Some(HEADER_UNDATED) => false,
            _ => return (Self::default(), usize::from(!text.is_empty())),
        };
        let mut grants = Self::default();
        let mut dropped = 0_usize;
        for line in lines {
            let fields: Vec<&str> = line.split(' ').collect();
            match (dated, fields.as_slice()) {
                (_, [LAST_FOLDER, folder]) if path_from(folder).is_some() => grants.last_folder = path_from(folder),
                // A grant names the file by device, inode and when it was
                // made (TODO-6629); a line without the last, as written
                // before, names no file for certain and is dropped.
                (true, [GRANT, volume, file, born, used, path]) => match (identity(volume, file, born), u64::from_str_radix(used, 16), path_from(path)) {
                    (Some(identity), Ok(used), Some(path)) => grants.record(Grant { path, identity, used }),
                    _ => dropped = dropped.saturating_add(1),
                },
                (false, [GRANT, volume, file, born, path]) => match (identity(volume, file, born), path_from(path)) {
                    (Some(identity), Some(path)) => grants.record(Grant { path, identity, used: now }),
                    _ => dropped = dropped.saturating_add(1),
                },
                _ => dropped = dropped.saturating_add(1),
            }
        }
        grants.expire(now);
        (grants, dropped)
    }

    /// The grants kept in `folder` at `now`, and how many lines were
    /// dropped. A file that is missing, unreadable or too long is no grants.
    #[must_use]
    pub fn load(folder: &Path, now: u64) -> (Self, usize) {
        use std::io::Read as _;
        let Ok(file) = std::fs::File::open(folder.join(FILE_NAME)) else { return (Self::default(), 0) };
        let mut text = String::new();
        if file.take(MAX_FILE.saturating_add(1)).read_to_string(&mut text).is_err() || text.len() as u64 > MAX_FILE {
            return (Self::default(), 1);
        }
        Self::parse(&text, now)
    }

    /// Keeps the grants in `folder`, whole.
    ///
    /// # Errors
    /// When it cannot be written.
    pub fn save(&self, folder: &Path) -> std::io::Result<()> {
        write_whole(folder, FILE_NAME, TEMPORARY_NAME, self.to_text())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test")]
mod tests {
    use super::*;

    /// A moment well after 1970, as the tests' clock.
    const NOW: u64 = 1_800_000_000;

    /// `path`, written as on macOS and Linux, absolute on this platform: a
    /// path from the root is not absolute on Windows, and a grant must be.
    fn absolute(path: &str) -> String {
        if cfg!(windows) { format!("C:{}", path.replace('/', "\\")) } else { path.to_owned() }
    }

    fn grant(path: &str, file: u64) -> Grant {
        Grant { path: PathBuf::from(absolute(path)), identity: FileIdentity { volume: 7, file, born: 9 }, used: NOW }
    }

    #[test]
    fn grants_round_trip_whatever_a_path_holds() {
        let mut grants = Grants { last_folder: Some(PathBuf::from(absolute("/home/a b"))), ..Grants::default() };
        grants.record(grant("/home/news\nof the day é.t42", 1));
        grants.record(Grant { used: NOW - 1, ..grant("/home/other.tti", 2) });
        let (read, dropped) = Grants::parse(&grants.to_text(), NOW);
        assert_eq!((read, dropped), (grants, 0));
    }

    #[test]
    fn a_line_that_breaks_a_rule_is_dropped() {
        let path = hexadecimal(Path::new(&absolute("/a"))).unwrap();
        let used = format!("{NOW:x}");
        let good = format!("{HEADER}\ngrant 7 1 9 {used} {path}\n");
        assert_eq!(Grants::parse(&good, NOW).0.find(Path::new(&absolute("/a"))), Some(&grant("/a", 1)));
        // "grant 7 1 2f61" is a line as written before a grant held when
        // its file was made (TODO-6629): it names no file for certain; and
        // "grant 7 1 9 2f61" one as written before a grant was dated.
        let bad_lines = [
            "grant 7 1".to_owned(),
            "grant 7 1 2f61".to_owned(),
            "grant 7 1 9 2f61".to_owned(),
            format!("grant 7 1 9 {used} 61"),
            format!("grant 7 1 9 {used} zz"),
            format!("grant 7 1 9 {used} 612f"),
            format!("grant x 1 9 {used} 2f61"),
            format!("grant 7 1 x {used} 2f61"),
            "grant 7 1 9 x 2f61".to_owned(),
            format!("grant 7 1 9 {used} 2f61 extra"),
            "folder 61".to_owned(),
            "another 1".to_owned(),
        ];
        for bad in bad_lines {
            let (read, dropped) = Grants::parse(&format!("{good}{bad}\n"), NOW);
            assert_eq!((read.len(), dropped), (1, 1), "{bad}");
        }
        assert_eq!(Grants::parse("grant 7 1 9 2f61\n", NOW), (Grants::default(), 1), "no header");
        assert_eq!(Grants::parse("", NOW), (Grants::default(), 0));
    }

    #[test]
    fn the_oldest_goes_first_and_a_new_grant_replaces_its_own() {
        let mut grants = Grants::default();
        for index in 0..=MAX_GRANTS {
            grants.record(grant(&format!("/{index}"), 1));
        }
        assert_eq!(grants.len(), MAX_GRANTS);
        assert!(grants.find(Path::new(&absolute("/0"))).is_none());
        grants.record(grant("/1", 9));
        assert_eq!(grants.len(), MAX_GRANTS);
        assert_eq!(grants.find(Path::new(&absolute("/1"))).map(|kept| kept.identity.file), Some(9));
    }

    /// REQ-7507: a grant used 89 days ago stands and is renewed by its use;
    /// one used 91 days ago is dropped. On the code before, a grant stood
    /// until 4,096 newer ones pushed it out, however long unused.
    #[test]
    fn a_grant_unused_for_its_expiry_is_dropped_and_one_used_is_renewed() {
        let day = SECONDS_PER_DAY;
        let mut grants = Grants::default();
        grants.record(Grant { used: NOW - 91 * day, ..grant("/old", 1) });
        grants.record(Grant { used: NOW - 89 * day, ..grant("/recent", 2) });
        let (mut read, _) = Grants::parse(&grants.to_text(), NOW);
        assert!(read.find(Path::new(&absolute("/old"))).is_none(), "unused for 91 days");
        assert!(read.find(Path::new(&absolute("/recent"))).is_some(), "unused for 89 days");
        assert!(read.used(Path::new(&absolute("/recent")), NOW));
        assert!(!read.expire(NOW + 89 * day), "renewed by its use");
        assert!(read.expire(NOW + GRANT_UNUSED_EXPIRY), "and unused for the expiry since");
        assert!(read.is_empty());
        // A grant dated after now, as a clock set back leaves it, expires
        // from now and not from its date.
        let mut ahead = Grants::default();
        ahead.record(Grant { used: NOW + 1000 * day, ..grant("/ahead", 3) });
        assert!(!ahead.expire(NOW));
        assert!(ahead.expire(NOW + GRANT_UNUSED_EXPIRY), "{ahead:?}");
    }

    /// REQ-7507: a file as written before grants were dated is read with
    /// each grant used when read, and written back dated; one holding more
    /// than `MAX_GRANTS` grants is read without error, the newest kept.
    #[test]
    fn an_undated_file_is_read_as_used_now_and_keeps_its_newest() {
        let mut text = format!("{HEADER_UNDATED}\n");
        for index in 0..MAX_GRANTS + 10 {
            let _ = writeln!(text, "grant 7 1 9 {}", hexadecimal(Path::new(&absolute(&format!("/{index}")))).unwrap());
        }
        let (read, dropped) = Grants::parse(&text, NOW);
        assert_eq!((read.len(), dropped), (MAX_GRANTS, 0));
        assert!(read.find(Path::new(&absolute("/9"))).is_none(), "the oldest went");
        assert_eq!(read.find(Path::new(&absolute(&format!("/{}", MAX_GRANTS + 9)))).map(|kept| kept.used), Some(NOW), "the newest, dated now");
        assert!(read.to_text().starts_with(&format!("{HEADER}\n")), "written back dated");
        assert_eq!(Grants::parse(&read.to_text(), NOW + GRANT_UNUSED_EXPIRY).0.len(), 0, "and they expire from the read");
    }

    /// REQ-1698: the broker's folder is beside the settings folder, the one
    /// place the confined core writes, and not in it.
    #[test]
    fn the_grants_folder_is_not_in_the_settings_folder() {
        let settings = Path::new("/home/a/.config/neoteletext");
        let broker = folder(settings).unwrap();
        assert_eq!(broker, Path::new("/home/a/.config/neoteletext-broker"));
        assert!(!broker.starts_with(settings));
    }
}
