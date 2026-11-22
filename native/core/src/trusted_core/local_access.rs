//! The log of local access (the browser's DEC-7466 item 4): every request
//! of a page, a script or the browser's own page loads for an address on
//! this computer or the local network, allowed or refused, as its fetcher
//! or web client told it, written to the channel's Log tab and the
//! browser's own log with the time, the tab and channel (or "file opened
//! from disk"), the address and port, the kind, the outcome and its
//! reason; nothing of the request's body or headers. A page cannot flood
//! either log: at most [`MAX_LOCAL_LOG_RECORDS_PER_WINDOW`] lines are
//! written for one channel in each [`LOCAL_LOG_WINDOW`], and the next line
//! after, or the channel's closing, says how many were not (REQ-7477).
//! And the indication of the strip, in the browser's own words built from
//! the list alone, said once to the interface at the start (item 3,
//! REQ-7476).

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use neoteletext::calendar::{civil_from_days, utc_now};
use protocol::ToInterface;
use protocol::console::Level;
use protocol::local_access::{LocalAccess, LocalAccessRecord, LocalOutcome};

use super::Core;

/// The most lines of local access written for one channel in one
/// [`LOCAL_LOG_WINDOW`] (REQ-7477, proposed there on 23 November 2026):
/// ten times what a developer's channel that polls a local server every
/// second needs, few enough that a page asking in a loop fills neither
/// log.
pub(super) const MAX_LOCAL_LOG_RECORDS_PER_WINDOW: u32 = 50;
/// The window the bound counts over: short enough that a flood is
/// summarised within seconds.
pub(super) const LOCAL_LOG_WINDOW: Duration = Duration::from_secs(10);
/// The words of the strip's indication (REQ-7476), each once, built from
/// the list and nothing else: never an address of it.
pub(super) const LOCAL_ACCESS_ON: &str = "Local network access on: ";
/// Every local address is allowed.
pub(super) const LOCAL_ACCESS_ALL: &str = "all";
/// `localhost` is among the items.
pub(super) const LOCAL_ACCESS_THIS_COMPUTER: &str = "this computer";
/// The nouns of the counts, one and more than one.
const ADDRESS: (&str, &str) = ("address", "addresses");
const RANGE: (&str, &str) = ("range", "ranges");
/// While page loads are given fewer addresses than scripts may reach,
/// until the engine's limit of four is lifted (REQ-7487): these words,
/// then how many.
pub(super) const LOCAL_ACCESS_PAGE_LOADS: &str = "; page loads: ";
/// Seconds in a day, minute and hour, for the line's time.
const SECONDS_PER_DAY: i64 = 86_400;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_MINUTE: i64 = 60;

/// The bound's count in the window under way, of one channel.
#[derive(Debug, Default)]
pub(super) struct Bound {
    since: Option<Instant>,
    written: u32,
    unwritten: u64,
}

/// Each channel's bound; a channel's goes when it closes.
pub(super) type Bounds = BTreeMap<u32, Bound>;

impl Bound {
    /// Whether a line may be written at `now`, and how many were not
    /// written before it in a window gone by, to be said first.
    fn admit(&mut self, now: Instant, told_unwritten: u32) -> (bool, Option<u64>) {
        let mut gone_by = None;
        if self.since.is_none_or(|since| now.saturating_duration_since(since) >= LOCAL_LOG_WINDOW) {
            gone_by = Some(std::mem::take(&mut self.unwritten)).filter(|&count| count > 0);
            self.since = Some(now);
            self.written = 0;
        }
        // What the helper could not send counts as not written too.
        self.unwritten = self.unwritten.saturating_add(u64::from(told_unwritten));
        if self.written >= MAX_LOCAL_LOG_RECORDS_PER_WINDOW {
            self.unwritten = self.unwritten.saturating_add(1);
            return (false, gone_by);
        }
        self.written = self.written.saturating_add(1);
        (true, gone_by)
    }
}

/// The time now in UTC, as the line says it.
fn utc_text() -> String {
    let seconds = utc_now();
    let (days, of_day) = (seconds.div_euclid(SECONDS_PER_DAY), seconds.rem_euclid(SECONDS_PER_DAY));
    let Some((year, month, day)) = civil_from_days(days) else { return String::from("(no time)") };
    let (hour, minute, second) = (of_day / SECONDS_PER_HOUR, of_day % SECONDS_PER_HOUR / SECONDS_PER_MINUTE, of_day % SECONDS_PER_MINUTE);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

/// The line for `record` asked by `who`.
pub(super) fn line(record: &LocalAccessRecord, who: &str, time: &str) -> String {
    let place = if record.port == 0 {
        record.target.clone()
    } else if record.target.contains(':') {
        format!("[{}]:{}", record.target, record.port)
    } else {
        format!("{}:{}", record.target, record.port)
    };
    format!("local access {time}: {who}: {} to {place}, {}", record.kind.words(), record.outcome.words())
}

/// The line that says `count` requests were not written.
fn unwritten_line(count: u64) -> String {
    format!("{count} local access requests were not logged")
}

/// What the strip's indication says of `local` (REQ-7476).
pub(super) fn indication(local: &LocalAccess) -> String {
    let summary = local.summary();
    let counted = |count: usize, (one, more): (&str, &str)| format!("{count} {}", if count == 1 { one } else { more });
    let mut parts = Vec::new();
    if summary.all {
        parts.push(String::from(LOCAL_ACCESS_ALL));
    } else {
        if summary.localhost {
            parts.push(String::from(LOCAL_ACCESS_THIS_COMPUTER));
        }
        if summary.addresses > 0 {
            parts.push(counted(summary.addresses, ADDRESS));
        }
        if summary.ranges > 0 {
            parts.push(counted(summary.ranges, RANGE));
        }
    }
    let mut said = format!("{LOCAL_ACCESS_ON}{}", parts.join(", "));
    if summary.page_loads_narrower {
        said = format!("{said}{LOCAL_ACCESS_PAGE_LOADS}{}", counted(local.engine_addresses().len(), ADDRESS));
    }
    said
}

impl Core {
    /// A fetcher or web client of `channel` told of a local access request
    /// of its tab `tab`, or of the channel's own page load: written, while
    /// the bound allows.
    pub(super) fn local_access_told(&mut self, channel: u32, record: &LocalAccessRecord) {
        let (admitted, gone_by) = self.local_access_bounds.entry(channel).or_default().admit(Instant::now(), record.unwritten);
        if let Some(count) = gone_by {
            self.log(Level::Warning, Some(channel), &unwritten_line(count));
        }
        if !admitted {
            return;
        }
        let who = match self.session.all_tabs().find(|tab| tab.channel.id == channel) {
            Some(tab) => match &tab.channel.web {
                Some(address) => format!("channel {address}"),
                None => String::from("file opened from disk"),
            },
            None => String::from("a channel since closed"),
        };
        let level = if record.outcome == LocalOutcome::Allowed { Level::Info } else { Level::Warning };
        self.log(level, Some(channel), &line(record, &who, &utc_text()));
    }

    /// The channel `channel` closed: what its bound did not write is said,
    /// and the bound goes.
    pub(super) fn local_access_closed(&mut self, channel: u32) {
        if let Some(bound) = self.local_access_bounds.remove(&channel)
            && bound.unwritten > 0
        {
            self.log(Level::Warning, Some(channel), &unwritten_line(bound.unwritten));
        }
    }

    /// At the start: the strip is told that local access is on, for every
    /// tab, and the log says what the flag allows, and that pages open
    /// from fewer addresses than scripts reach while the engine's own
    /// check holds only exact addresses (DEC-7466 version 4, point 3).
    pub(super) fn local_access_at_start(&mut self) -> Result<(), String> {
        let Some(local) = self.allow_local.clone() else { return Ok(()) };
        self.log(Level::Warning, None, &format!("local access is on: {}", local.argument()));
        if local.summary().page_loads_narrower {
            let exact: Vec<String> = local.engine_addresses().iter().map(ToString::to_string).collect();
            self.log(
                Level::Warning,
                None,
                &format!(
                    "local access: a page is opened from a local address only when it is one of {}, until the engine's own check is changed; scripts reach all the list allows",
                    exact.join(", ")
                ),
            );
        }
        self.send_untargeted(&ToInterface::LocalAccess(indication(&local)))
    }
}

#[cfg(test)]
mod tests;
