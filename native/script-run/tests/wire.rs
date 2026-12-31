//! The browser's process boundaries in a run (REQ-8058 part 1,
//! TODO-8055): every message a step makes cross one is written and read
//! back by the protocol crate's own writer and reader, and a refusal ends
//! the run with status 5, naming the boundary, the message and the error.

mod common;

use common::{Given, log, message, run, status};
use script_run::Status;

/// A script page with no rule table that watches a metered value, as the
/// ReGIS demonstration's page 743 does: its decoder tells the trusted
/// core the scripts' watch list in a `RulesOpen` of generation 0
/// (script-api.md section 3.5.8; DEC-8053).
const WATCHES_A_LEVEL: &str = r#"/*! nt { "api": 3, "tick": 1 } */
const level = nt.sound.channels[0].watch("level");
nt.addEventListener("tick", (event) => {
  if (event.tick === 30) nt.log(`level ${level.value}`);
});
"#;

/// TODO-8055 item 4, DEC-8053: the page runs. On the protocol crate as it
/// was at browser commit cf7421c3 the decoder's writer refused the
/// message ("invalid value: rules of no table"), and the run ends with
/// status 5 naming it, where the runner before REQ-8058 passed the page.
#[test]
fn a_page_with_no_table_that_watches_a_level_runs() {
    let made = run(&Given { arguments: &["--ticks", "40"], page: Some(WATCHES_A_LEVEL), ..Given::default() });
    assert_eq!(status(&made), Status::Matched, "{}\n{:#?}", message(&made), log(&made));
    assert!(log(&made).iter().any(|line| line.ends_with("level 0")), "{:#?}", log(&made));
}
