//! The engine's side tables are held to its page store (security review
//! of 3 December 2026, P10-2; TODO-7599 section 2): a channel that sends
//! many distinct page and sub-code pairs makes the store forget its
//! oldest, and the tables beside it forget them too.

#![allow(clippy::arithmetic_side_effects, reason = "a test counts what it made")]

use super::Engine;

/// The store the tests' engine has room for: small, so that the test is
/// quick and goes well past it.
const STORE_PAGES: usize = 16;
/// The sub-pages sent: twelve times the store.
const SUB_PAGES: u16 = 192;

/// The `index`th sub-code: EN 300 706 gives sub-codes
/// 0000 to 3F7F, the second byte at most 7F.
fn code(index: u16) -> u16 {
    index / 0x80 * 0x100 + index % 0x80
}

/// A fetched TTI sub-page of page `page` and sub-code `sub` with four
/// `LN` lines, as Appendix A's probe (`p10-probe ln`) in TODO-7599 sends.
fn tti(page: u16, sub: u16) -> String {
    format!("PN,{page:03X}00\nSC,{sub:04X}\nOL,1,TEXT\nLN,R,101,Red\nLN,G,102,Green\nLN,Y,103,Yellow\nLN,C,104,Cyan\n")
}

/// P10-2: after many more sub-pages than the store holds, each fed and
/// drained as the decoder's loop does, the receiver's rows are no more
/// than twice the store and the pages started no more than the store.
/// Before the fix both held one entry for every sub-page ever sent.
#[test]
fn the_receiver_rows_and_the_pages_started_are_held_to_the_store() {
    let mut engine = Engine::with_store(STORE_PAGES);
    for sub in 0..SUB_PAGES {
        let _ = engine.feed_whole(false, false, tti(0x100, code(sub)).as_bytes());
        let _ = engine.take_changed();
        let _ = engine.take_store_full();
    }
    assert!(engine.receiver_rows.len() <= 2 * STORE_PAGES, "receiver rows: {} for a store of {STORE_PAGES}", engine.receiver_rows.len());
    assert!(engine.started_pages.len() <= STORE_PAGES, "pages started: {} for a store of {STORE_PAGES}", engine.started_pages.len());
}

/// P10-2: a row is kept while its sub-page is in the store: the last
/// sub-page sent, which the store holds, keeps its row.
#[test]
fn a_stored_sub_pages_row_is_kept() {
    let mut engine = Engine::with_store(STORE_PAGES);
    for sub in 0..SUB_PAGES {
        let _ = engine.feed_whole(false, false, tti(0x100, code(sub)).as_bytes());
    }
    assert!(engine.receiver_rows.contains_key(&(0x100, code(SUB_PAGES - 1))), "the newest sub-page's row");
}
