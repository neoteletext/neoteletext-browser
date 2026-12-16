//! A NAPLPS blink cycles as fast as the format allows: the owner removed
//! the shortest cycle, `MIN_BLINK_CYCLE_TENTHS`, with every rule taken
//! from WCAG (DEC-7729). Before, a blink whose on and off times together
//! were under four tenths of a second was refused with a `RangeError`.
#![allow(clippy::unwrap_used, clippy::panic, reason = "tests")]

mod common;

use common::{Opens as _, assert_checks, container, lines, opening, script, tick};
use protocol::script::{ContextId, Renderer};

/// A page context on a NAPLPS page that defines two colours, then paints
/// blinks between them through version 3's `blink` instruction (section
/// 7.9): every cycle the format holds is taken, the fastest, one tenth on
/// and one off, included, and the forms that only end a blink.
#[test]
fn a_blink_of_any_cycle_the_format_holds_is_taken() {
    let source = script(
        r#"
        const n = nt.naplps;
        const dark = n.colorMap.define("dark", { green: 0, red: 0, blue: 0 });
        const light = n.colorMap.define("light", { green: 1, red: 1, blue: 1 });
        const blink = (on, off) => n.paint([{ op: "selectColor", entry: dark }, { op: "blink", groups: [{ to: light, on, off }] }]);
        equal("one tenth on and one off", blink(1, 1), undefined);
        equal("three tenths in all", blink(2, 1), undefined);
        equal("four tenths in all", blink(2, 2), undefined);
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
