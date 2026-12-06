//! A context's top level counts towards the budget over a second
//! (script-api.md section 3.2 rule 3; finding P09-3 of the security review
//! of 3 December 2026, TODO-7595 section 2). Before, a top level's time
//! entered only the step budget that the next step sets to zero, so a
//! channel whose every page spun just under `START_TIME_LIMIT` at its top
//! level, then went to its next page (twice a second with no viewer's
//! activation), kept a processor busy and was never stopped.
mod common;

use std::time::Duration;

use common::{Opens as _, limited, opening, tick, timed};
use neoteletext_script::limits::{SECOND_TIME_BUDGET, START_TIME_LIMIT, TICKS_PER_SECOND};
use protocol::script::{ContextId, FailReason};

/// How many pages are opened, one after another, at one tick each, well
/// within one second of ticks (`TICKS_PER_SECOND`): their top levels' time
/// together is well past the second's budget, even when the busy loop runs
/// twice as fast as measured.
const OPENINGS: u32 = 7;
/// What each top level is to spin for: a third of the second's budget, so
/// that no one opening passes the budget or `START_TIME_LIMIT` alone, even
/// when the loop runs twice as slowly as measured, and `OPENINGS` of them
/// pass it even when it runs twice as fast.
const SPIN: Duration = SECOND_TIME_BUDGET.checked_div(3).unwrap();
const _: () = assert!(SPIN.as_nanos() * 2 < START_TIME_LIMIT.as_nanos() && SPIN.as_nanos() * 2 < SECOND_TIME_BUDGET.as_nanos());
const _: () = assert!(SPIN.saturating_mul(OPENINGS).as_nanos() / 2 > SECOND_TIME_BUDGET.as_nanos());

/// How many turns of a script's busy loop take about `target` on this
/// machine now: measured by running the loop at a top level, since a
/// script has no clock to stop itself by (as `tests/budget.rs` measures).
fn turns_for(target: Duration) -> u64 {
    // About 40 ms of compiled code on chunko (6 December 2026): long
    // enough that the time a container takes to open, which is taken
    // away, does not drown it. Under wasmi 20,000 turns were as long.
    const PROBE_TURNS: u64 = 1_000_000;
    let burn = |turns: u64| {
        let mut container = limited();
        let source = format!("(function () {{ let x = 0; for (let j = 0; j < {turns}; j++) {{ x += j; }} }})();");
        timed(|| container.open_with(opening(ContextId::Page), source.as_bytes()).unwrap()).1.running
    };
    let empty = (0..3).map(|_| burn(0)).min().unwrap();
    let probe = (0..3).map(|_| burn(PROBE_TURNS)).min().unwrap().saturating_sub(empty).max(Duration::from_micros(50));
    (u128::from(PROBE_TURNS) * target.as_nanos() / probe.as_nanos()).max(1).try_into().unwrap()
}

#[test]
fn pages_that_spin_at_their_top_level_are_stopped_by_the_second() {
    common::unless_starved(|| {
        let turns = turns_for(SPIN);
        // The loop as `turns_for` measured it.
        let source = format!("(function () {{ let x = 0; for (let j = 0; j < {turns}; j++) {{ x += j; }} }})();");
        let mut container = limited();
        let mut stopped_at = None;
        // Each page's top level, then a step, then the page goes, as the
        // script host closes a page context and opens the next one's when
        // its channel navigates.
        assert!(u64::from(OPENINGS) < TICKS_PER_SECOND, "the openings fit one second of ticks");
        for at in 0..u64::from(OPENINGS) {
            if container.open_with(opening(ContextId::Page), source.as_bytes()).is_err() {
                stopped_at = Some(at);
                break;
            }
            let _ = container.step(&tick(u32::try_from(at).unwrap(), at));
            if container.stop_reason().is_some() {
                stopped_at = Some(at);
                break;
            }
            container.close(ContextId::Page);
        }
        let stopped_at = stopped_at.unwrap_or_else(|| panic!("{OPENINGS} top levels of about {SPIN:?} each, within a second of ticks, and no stop"));
        assert_eq!(container.stop_reason(), Some(FailReason::Time), "stopped after opening {stopped_at}");
        assert!(stopped_at > 0, "one top level alone passed the second's budget: this machine is too slow now for the test to mean anything");
    });
}
