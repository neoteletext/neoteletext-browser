//! The broker's log of files (DEC-7471 item 4, REQ-7506): every file or
//! folder the broker reads or writes for the trusted core, and every such
//! request it refuses, one line in the browser's own log with the time,
//! the path, which process asked, what allowed it or why it was refused,
//! and nothing of the file's contents. A compromised core asking for files
//! nobody chose is then visible. A flood cannot fill the log: at most
//! [`MAX_FILE_LOG_RECORDS_PER_WINDOW`] lines are written in each
//! [`FILE_LOG_WINDOW`], and the next line after says how many were not.

use std::path::Path;
use std::time::{Duration, Instant};

use neoteletext::calendar::{civil_from_days, utc_now};
use neoteletext::source::Refusal;

/// The most lines written in one [`FILE_LOG_WINDOW`] (REQ-7506, as the
/// local access log's REQ-7477): ten times what a viewer opening a folder
/// channel of page files needs, few enough that a core asking in a loop
/// does not fill the log.
pub(super) const MAX_FILE_LOG_RECORDS_PER_WINDOW: u32 = 50;
/// The window the bound counts over: short enough that a flood is
/// summarised within seconds.
pub(super) const FILE_LOG_WINDOW: Duration = Duration::from_secs(10);
/// The most bytes of a path a line holds (REQ-7506): a path is at most
/// `confine::broker::MAX_TEXT` bytes on the wire, and a line of a log is
/// read by a person; the rest is cut, with an ellipsis.
pub(super) const MAX_FILE_LOG_PATH_BYTES: usize = 1024;
/// What ends a path cut short.
const ELLIPSIS: &str = "…";
/// Seconds in a day, hour and minute, for the line's time.
const SECONDS_PER_DAY: i64 = 86_400;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_MINUTE: i64 = 60;
/// Which process asked: the broker reads and writes files for the trusted
/// core alone, which says nothing of the tab it asks for.
const ASKER: &str = "the trusted core";

/// What the file was read or written as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Use {
    /// A channel's file or folder, or a bookmarks file to import.
    Channel,
    /// A page file's script from its own folder.
    Script,
    /// A picture to convert.
    Picture,
    /// A font for pictures.
    Font,
    /// A converted page saved where the viewer chose.
    Save,
}

impl Use {
    fn words(self) -> &'static str {
        match self {
            Self::Channel => "read a channel",
            Self::Script => "read a script",
            Self::Picture => "read a picture",
            Self::Font => "read a font",
            Self::Save => "write a saved page",
        }
    }
}

/// What allowed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Allowed {
    /// A grant, kept or for the run (DEC-1551 item 1).
    Grant,
    /// The interface declared it a moment ago (REQ-1698 item 3).
    Declaration,
    /// Named to the broker: its command line, a second start or the
    /// chooser (REQ-1698 item 2).
    Named,
    /// The viewer's choice in the file or save dialog for this use.
    Chosen,
}

impl Allowed {
    fn words(self) -> &'static str {
        match self {
            Self::Grant => "allowed by its grant",
            Self::Declaration => "allowed by the interface's declaration",
            Self::Named => "allowed as named to the broker",
            Self::Chosen => "allowed as chosen in the dialog",
        }
    }
}

/// The bound's count in the window under way.
#[derive(Debug, Default)]
pub(super) struct FileLog {
    since: Option<Instant>,
    written: u32,
    unwritten: u64,
    /// Every line written, for the broker's tests to read.
    #[cfg(test)]
    pub(super) written_lines: Vec<String>,
}

impl FileLog {
    /// The lines to write at `now`, at the time `time`, for `path` used as
    /// `used`, allowed or refused: first, in a new window, how many the
    /// last did not write; then the record, unless the window's bound is
    /// reached, when it is counted instead.
    pub(super) fn lines(&mut self, now: Instant, time: &str, used: Use, path: &Path, outcome: Result<Allowed, Refusal>) -> Vec<String> {
        let mut lines = Vec::new();
        if self.since.is_none_or(|since| now.saturating_duration_since(since) >= FILE_LOG_WINDOW) {
            let gone_by = std::mem::take(&mut self.unwritten);
            if gone_by > 0 {
                lines.push(format!("{gone_by} file requests were not logged"));
            }
            self.since = Some(now);
            self.written = 0;
        }
        if self.written >= MAX_FILE_LOG_RECORDS_PER_WINDOW {
            self.unwritten = self.unwritten.saturating_add(1);
            return lines;
        }
        self.written = self.written.saturating_add(1);
        let outcome = match outcome {
            Ok(allowed) => allowed.words().to_owned(),
            Err(refusal) => format!("refused: {}", refusal.reason()),
        };
        lines.push(format!("file access {time}: {ASKER}: {} {}, {outcome}", used.words(), shown(path)));
        lines
    }

    /// Writes the lines for one access to the browser's own log, the
    /// broker's standard error.
    pub(super) fn record(&mut self, used: Use, path: &Path, outcome: Result<Allowed, Refusal>) {
        for line in self.lines(Instant::now(), &utc_text(), used, path, outcome) {
            eprintln!("neoteletext: {line}");
            #[cfg(test)]
            self.written_lines.push(line);
        }
    }
}

/// `path` as the line shows it: at most [`MAX_FILE_LOG_PATH_BYTES`] bytes
/// of it, cut at a character, and an ellipsis.
fn shown(path: &Path) -> String {
    let whole = path.display().to_string();
    if whole.len() <= MAX_FILE_LOG_PATH_BYTES {
        return whole;
    }
    let cut = (0..=MAX_FILE_LOG_PATH_BYTES).rev().find(|&at| whole.is_char_boundary(at)).unwrap_or(0);
    format!("{}{ELLIPSIS}", whole.get(..cut).unwrap_or_default())
}

/// The time now in UTC, as the line says it.
fn utc_text() -> String {
    let seconds = utc_now();
    let (days, of_day) = (seconds.div_euclid(SECONDS_PER_DAY), seconds.rem_euclid(SECONDS_PER_DAY));
    let Some((year, month, day)) = civil_from_days(days) else { return String::from("(no time)") };
    let (hour, minute, second) = (of_day / SECONDS_PER_HOUR, of_day % SECONDS_PER_HOUR / SECONDS_PER_MINUTE, of_day % SECONDS_PER_MINUTE);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIME: &str = "2026-11-23 08:00:00 UTC";

    /// REQ-7506: each kind of access gives exactly its line.
    #[test]
    fn each_access_gives_its_line() {
        let mut log = FileLog::default();
        let now = Instant::now();
        let path = Path::new("/home/a/news.t42");
        let mut line = |used, outcome| log.lines(now, TIME, used, path, outcome);
        assert_eq!(
            line(Use::Channel, Ok(Allowed::Grant)),
            ["file access 2026-11-23 08:00:00 UTC: the trusted core: read a channel /home/a/news.t42, allowed by its grant"]
        );
        assert_eq!(
            line(Use::Channel, Ok(Allowed::Declaration)),
            ["file access 2026-11-23 08:00:00 UTC: the trusted core: read a channel /home/a/news.t42, allowed by the interface's declaration"]
        );
        assert_eq!(
            line(Use::Script, Err(Refusal::NotGiven)),
            ["file access 2026-11-23 08:00:00 UTC: the trusted core: read a script /home/a/news.t42, refused: nobody gave it"]
        );
        assert_eq!(
            line(Use::Save, Ok(Allowed::Chosen)),
            ["file access 2026-11-23 08:00:00 UTC: the trusted core: write a saved page /home/a/news.t42, allowed as chosen in the dialog"]
        );
        assert_eq!(
            line(Use::Picture, Err(Refusal::HardLinked)),
            ["file access 2026-11-23 08:00:00 UTC: the trusted core: read a picture /home/a/news.t42, refused: it has a second name (a hard link)"]
        );
    }

    /// REQ-7506: 60 requests in a window write 50 lines, and the first line
    /// of the next window says the other 10 were not logged.
    #[test]
    fn a_flood_is_bounded_and_counted() {
        let mut log = FileLog::default();
        let start = Instant::now();
        let path = Path::new("/home/a/news.t42");
        let written: usize = (0..60).map(|_| log.lines(start, TIME, Use::Channel, path, Err(Refusal::NotGiven)).len()).sum();
        assert_eq!(written, usize::try_from(MAX_FILE_LOG_RECORDS_PER_WINDOW).unwrap());
        let next = log.lines(start + FILE_LOG_WINDOW, TIME, Use::Channel, path, Ok(Allowed::Named));
        assert_eq!(next.len(), 2);
        assert_eq!(next[0], "10 file requests were not logged");
        assert!(next[1].ends_with("allowed as named to the broker"));
    }

    /// REQ-7506: a path of 2,000 bytes is cut at 1,024, at a character.
    #[test]
    fn a_long_path_is_cut() {
        let long = format!("/{}", "é".repeat(1000));
        let shown = shown(Path::new(&long));
        assert!(shown.ends_with(ELLIPSIS));
        let kept = shown.strip_suffix(ELLIPSIS).unwrap();
        assert!(kept.len() <= MAX_FILE_LOG_PATH_BYTES && kept.len() > MAX_FILE_LOG_PATH_BYTES - 2, "{}", kept.len());
        assert!(long.starts_with(kept));
    }
}
