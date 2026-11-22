//! The gateway's own part of every lookup and connection (the browser's
//! DEC-7470 item 1): what both of this program's paths, the channel
//! fetcher's transport and the web client, hold in common beyond the one
//! rule (`crate::web::local`, the engine's `neoteletext-local-access`).
//! Today it is the bound on the names a partition looks up (REQ-7482); the
//! resolving and connecting move here as the gateway grows (TODO-7497).

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The window the bound on new names counts over (REQ-7482).
pub(crate) const LOOKUP_WINDOW: Duration = Duration::from_secs(10);
/// The most distinct names one process looks up in a [`LOOKUP_WINDOW`]
/// (REQ-7482, proposed there on 23 November 2026): several times what a
/// channel page and its script name, while a page that encodes data in the
/// names it looks up is held to about three new names a second. To be
/// measured against the example channel before it is fixed (TODO-7497).
pub(crate) const MAX_NEW_NAMES_PER_WINDOW: usize = 32;

/// The names looked up in the window under way, and how many were refused.
#[derive(Debug, Default)]
pub(crate) struct Lookups {
    state: Mutex<Window>,
}

#[derive(Debug, Default)]
struct Window {
    since: Option<Instant>,
    names: Vec<String>,
    refused: u64,
}

impl Lookups {
    /// Whether `name` may be looked up at `now`: a name already looked up
    /// in the window may always be again; a new one while fewer than
    /// [`MAX_NEW_NAMES_PER_WINDOW`] have been. The first refusal of a
    /// window, and the count of them when the window ends, go to the
    /// browser's own log (the process's standard error, which the browser
    /// keeps).
    pub(crate) fn admit(&self, name: &str, now: Instant) -> bool {
        let mut window = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if window.since.is_none_or(|since| now.saturating_duration_since(since) >= LOOKUP_WINDOW) {
            if window.refused > 0 {
                eprintln!(
                    "neoteletext-fetcher: {} name lookups were refused in {} seconds, past {MAX_NEW_NAMES_PER_WINDOW} new names",
                    window.refused,
                    LOOKUP_WINDOW.as_secs()
                );
            }
            *window = Window { since: Some(now), names: Vec::new(), refused: 0 };
        }
        let name = name.trim_end_matches('.').to_ascii_lowercase();
        if window.names.contains(&name) {
            return true;
        }
        if window.names.len() >= MAX_NEW_NAMES_PER_WINDOW {
            if window.refused == 0 {
                eprintln!(
                    "neoteletext-fetcher: a name lookup was refused: more than {MAX_NEW_NAMES_PER_WINDOW} new names in {} seconds",
                    LOOKUP_WINDOW.as_secs()
                );
            }
            window.refused = window.refused.saturating_add(1);
            return false;
        }
        window.names.push(name);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// REQ-7482: 32 new names in a window are looked up and the 33rd is
    /// not; the same names again are not counted; after the window, new
    /// names are looked up again.
    #[test]
    fn new_names_are_bounded_in_each_window() {
        let lookups = Lookups::default();
        let start = Instant::now();
        let name = |n: usize| format!("n{n}.example");
        for n in 0..MAX_NEW_NAMES_PER_WINDOW {
            assert!(lookups.admit(&name(n), start), "{n}");
        }
        assert!(!lookups.admit(&name(MAX_NEW_NAMES_PER_WINDOW), start), "one past the bound");
        assert!(lookups.admit(&name(0), start) && lookups.admit("N1.EXAMPLE.", start), "a name already looked up, in any spelling");
        assert!(lookups.admit(&name(MAX_NEW_NAMES_PER_WINDOW), start + LOOKUP_WINDOW), "a new window");
    }
}
