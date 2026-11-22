//! REQ-7476: the strip's indication of local access, drawn for every tab
//! while the trusted core says it, and never without.

use alloc::string::String;
use alloc::vec::Vec;

use crate::browser::Browser;
use crate::test_canvas::Recorder;

const SAID: &str = "Local network access on: this computer, 2 addresses, 1 range";

fn texts(browser: &mut Browser) -> Vec<String> {
    let mut canvas = Recorder::new();
    browser.draw(&mut canvas, 1440.0, 900.0, 0);
    canvas.texts.iter().map(|(_, text)| text.clone()).collect()
}

/// Drawn in the strip while the trusted core says it, for each tab in
/// turn; never without.
#[test]
fn the_strip_shows_the_indication_only_while_it_is_said() {
    let (mut browser, _) = crate::browser::fixture::browser();
    assert!(!texts(&mut browser).iter().any(|text| text.starts_with("Local network access")), "no flag, no words");
    browser.set_local_access(SAID.into());
    assert!(texts(&mut browser).iter().any(|text| text == SAID));
    // The other tab, made active, shows it too.
    browser.set_tabs(browser.tabs.clone(), 1);
    assert!(texts(&mut browser).iter().any(|text| text == SAID), "every tab");
}
