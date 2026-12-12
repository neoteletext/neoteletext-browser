//! A context's top level counts towards the budget over a second
//! (script-api.md section 3.2 rule 3; finding P09-3 of the security review
//! of 3 December 2026, TODO-7595 section 2). Before that finding, a top
//! level's time entered only the step budget that the next step sets to
//! zero, so a channel whose every page spun at its top level, then went to
//! its next page (twice a second with no viewer's activation), kept a
//! processor busy. Since REQ-7744 such a channel is slowed and never
//! stopped: once its window holds the second's budget, the next opening
//! waits, with its source, and its top level runs when the window has
//! room again.
mod common;

use std::time::Duration;

use common::{Opens as _, limited, lines, opening, tick, timed, view};
use neoteletext_script::limits::{SECOND_TIME_BUDGET, TICKS_PER_SECOND};
use neoteletext_script::{Container, InProcess, LinkError, ScriptLink as _, Settings};
use protocol::script::Batch;
use protocol::script::ContextId;

/// How many pages are opened, one after another, at one tick each, well
/// within one second of ticks (`TICKS_PER_SECOND`): their top levels' time
/// together is well past the second's budget, even when the busy loop runs
/// twice as fast as measured.
const OPENINGS: u32 = 7;
/// What each top level is to spin for: a third of the second's budget, so
/// that no one opening passes the budget alone, even when the loop runs
/// twice as slowly as measured, and `OPENINGS` of them pass it even when
/// it runs twice as fast.
const SPIN: Duration = SECOND_TIME_BUDGET.checked_div(3).unwrap();
const _: () = assert!(SPIN.as_nanos() * 2 < SECOND_TIME_BUDGET.as_nanos());
/// The most steps an opening is given to run its top level in: two
/// seconds of ticks, past any window that could hold it back.
const MOST_STEPS: u64 = 2 * TICKS_PER_SECOND;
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

/// What the test opens pages in: a container, or the link the script
/// host and the runner use, which ends its container when the last context
/// closes and makes another for the next opening.
trait Pages {
    fn open_page(&mut self, source: &[u8]) -> Result<(), LinkError>;
    fn step_at(&mut self, at: u64) -> Result<Batch, LinkError>;
    fn close_page(&mut self);
}

impl Pages for Container {
    fn open_page(&mut self, source: &[u8]) -> Result<(), LinkError> {
        self.open_with(opening(ContextId::Page), source)
    }
    fn step_at(&mut self, at: u64) -> Result<Batch, LinkError> {
        self.step(&tick(u32::try_from(at).unwrap(), at))
    }
    fn close_page(&mut self) {
        self.close(ContextId::Page);
    }
}

impl Pages for InProcess {
    fn open_page(&mut self, source: &[u8]) -> Result<(), LinkError> {
        let mut open = opening(ContextId::Page);
        open.source_bytes = u32::try_from(source.len()).unwrap();
        self.open(open, source)
    }
    fn step_at(&mut self, at: u64) -> Result<Batch, LinkError> {
        self.step(tick(u32::try_from(at).unwrap(), at))
    }
    fn close_page(&mut self) {
        self.close(ContextId::Page);
    }
}

/// Opens `OPENINGS` pages one after another in `pages`, each spinning for
/// [`SPIN`] at its top level, and steps each until its top level has run:
/// nothing is ever stopped, and at least one opening waited for the
/// window to have room.
fn spinning_pages_are_slowed(pages: &mut dyn Pages) {
    let turns = turns_for(SPIN);
    // The tick of each step, rising across the openings.
    let mut at = 0_u64;
    // How many openings ran their top level in a later step than the one
    // after their opening: those that waited.
    let mut waited = 0;
    assert!(u64::from(OPENINGS) < TICKS_PER_SECOND, "the openings would fit one second of ticks");
    for opening_number in 0..OPENINGS {
        // The loop as `turns_for` measured it, then a line that says the
        // top level ran.
        let source =
            format!("(function () {{ let x = 0; for (let j = 0; j < {turns}; j++) {{ x += j; }} }})(); console.log('top level {opening_number} ran');");
        // Each page's top level, then steps until it has run, and the page
        // goes, as the script host closes a page context and opens the
        // next one's when its channel navigates.
        pages.open_page(source.as_bytes()).unwrap_or_else(|error| panic!("opening {opening_number} was refused: {error}"));
        let ran = format!("top level {opening_number} ran");
        let mut steps = 0;
        loop {
            let batch = pages.step_at(at).unwrap_or_else(|error| panic!("tick {at}: {error}"));
            at += 1;
            steps += 1;
            assert!(view(&batch).states.iter().all(|state| state.stopped.is_none()), "stopped at opening {opening_number}: {:?}", lines(&batch));
            if lines(&batch).contains(&ran) {
                break;
            }
            assert!(steps < MOST_STEPS, "opening {opening_number}'s top level never ran");
        }
        if steps > 1 {
            waited += 1;
        }
        pages.close_page();
    }
    assert!(waited > 0, "{OPENINGS} top levels of about {SPIN:?} each and none waited");
}

/// REQ-7744 item 4 and finding P09-3, in one container.
#[test]
fn pages_that_spin_at_their_top_level_are_slowed_and_never_stopped() {
    common::unless_starved(|| {
        let mut container = limited();
        spinning_pages_are_slowed(&mut container);
        assert_eq!(container.stop_reason(), None);
    });
}

/// The same through the link the script host and the runner use, which
/// ends its container whenever the last context closes: a channel with
/// page scripts alone closes its last context at every change of page,
/// and each new container started with an empty window, so that such a
/// channel was never held to its share. The next container now takes on
/// what the last one's scripts used.
#[test]
fn a_new_container_for_the_next_page_restores_no_budget() {
    common::unless_starved(|| {
        let mut link = InProcess::new(common::engine().clone(), Settings::default());
        spinning_pages_are_slowed(&mut link);
    });
}
