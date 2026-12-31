//! The figures of neoteletext-common's `docs/page-rules.md` that the timed
//! tests of a key's sound and level hold (REQ-6535), defined once for the
//! test between threads (`rules_latency.rs`), the test between the real
//! processes (`timed_processes.rs`) and the latter's stand-in for the
//! interface (`examples/timed_interface.rs`).

#![allow(dead_code, reason = "each test uses part of this")]

use std::time::Duration;

/// RULE-66: the keys timed, at least 200.
pub const KEYS: usize = 200;
/// RULE-64: at most 17 milliseconds from a key to the first sample of its
/// note handed to the output device, and 9 or less in the median, on a
/// device buffer of 480 frames (10 milliseconds), RULE-64's last row.
pub const SOUND_MOST: Duration = Duration::from_millis(17);
pub const SOUND_MEDIAN: Duration = Duration::from_millis(9);
/// RULE-65: the meter segment shown for the metered level, at most 45
/// milliseconds after the key and 30 in the median: the report of a
/// `becomes` rule on the level in the test between threads, and since
/// DEC-8074 the decoder's drawing of the segment a page's script shows in
/// the test between the real processes.
pub const LEVEL_MOST: Duration = Duration::from_millis(45);
pub const LEVEL_MEDIAN: Duration = Duration::from_millis(30);
/// The keys the stand-in interface presses before the timed ones, which
/// are not timed: the first note after the page opens may find the output
/// device changing to its small buffer (RULE-97).
pub const WARM_UP_KEYS: usize = 1;
