//! A NAPLPS blink may flash at most three times a second (script-api.md
//! section 10.5; WCAG 2.2 success criterion 2.3.1; rdm TODO-7276 step 1,
//! the security review of 3 December 2026, finding P02-1): a blink whose
//! on and off times together are under a third of a second is refused
//! with a `RangeError` naming `MIN_BLINK_CYCLE_TENTHS`. Before, one tenth
//! on and one off was taken, and started a flash of five a second that
//! ran until the page ended.
#![allow(clippy::unwrap_used, clippy::panic, reason = "tests")]

mod common;

use common::{Opens as _, assert_checks, container, lines, opening, script, tick};
use protocol::script::{ContextId, Renderer};

/// A page context on a NAPLPS page that defines two colours, then asks for
/// blinks between them: too fast ones refused, the slowest allowed one and
/// the forms that only end a blink taken.
#[test]
fn a_blink_faster_than_three_flashes_a_second_is_refused() {
    let source = script(
        r##"
        const n = nt.naplps;
        n.colours.define("dark", "#000");
        n.colours.define("light", "#fff");
        throws("one tenth on and one off", RangeError, "MIN_BLINK_CYCLE_TENTHS", () => n.colours.blink("dark", { to: "light", on: 1, off: 1 }));
        throws("three tenths in all", RangeError, "MIN_BLINK_CYCLE_TENTHS", () => n.colours.blink("dark", { to: "light", on: 2, off: 1 }));
        equal("nothing started", nt.budget().blinks.used, 0);
        n.colours.blink("dark", { to: "light", on: 2, off: 2 });
        equal("four tenths in all is three flashes a second or fewer", nt.budget().blinks.used, 1);
        n.colours.blink("dark", { to: "light", on: 0, off: 1 });
        equal("an interval of nothing only ends it", nt.budget().blinks.used, 0);
        done();
    "##,
    );
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.renderer = Renderer::Naplps;
    container.open_with(open, source.as_bytes()).expect("the page opens");
    assert_checks(&lines(&container.step(&tick(0, 0)).unwrap()), 5);
}
