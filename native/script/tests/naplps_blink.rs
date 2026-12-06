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

/// A page context on a NAPLPS page that defines two colours, then paints
/// blinks between them through version 3's `blink` instruction (section
/// 7.9): too fast ones refused whole, the slowest allowed one and the
/// forms that only end a blink taken.
#[test]
fn a_blink_faster_than_three_flashes_a_second_is_refused() {
    let source = script(
        r#"
        const n = nt.naplps;
        const dark = n.colorMap.define("dark", { green: 0, red: 0, blue: 0 });
        const light = n.colorMap.define("light", { green: 1, red: 1, blue: 1 });
        const blink = (on, off) => n.paint([{ op: "selectColor", entry: dark }, { op: "blink", groups: [{ to: light, on, off }] }]);
        throws("one tenth on and one off", RangeError, "MIN_BLINK_CYCLE_TENTHS", () => blink(1, 1));
        throws("three tenths in all", RangeError, "MIN_BLINK_CYCLE_TENTHS", () => blink(2, 1));
        equal("four tenths in all is three flashes a second or fewer", blink(2, 2), undefined);
        equal("an interval of nothing only ends it", blink(0, 1), undefined);
        done();
    "#,
    );
    let mut container = container();
    let mut open = opening(ContextId::Page);
    open.renderer = Renderer::Naplps;
    container.open_with(open, source.as_bytes()).expect("the page opens");
    assert_checks(&lines(&container.step(&tick(0, 0)).unwrap()), 4);
}
