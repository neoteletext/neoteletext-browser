//! The channel the timed tests of a key's sound and level open (REQ-6535;
//! neoteletext-common's `docs/page-rules.md` RULE-64 to RULE-66, as the
//! owner's DEC-8074 moved them from a page rule table to a page's
//! script): a static channel of two pages, written by the test into a
//! folder of its own and served on this computer, as a channel's static
//! host serves it.
//!
//! - **800** claims the key A (script-api.md section 4.6). Its script
//!   plays middle C on synth7 for as long as A is held, and watches the
//!   sound's metered level (section 3.5.8). When that level first reaches
//!   a meter's lowest segment it draws the segment, and when the level
//!   falls back it clears it. This is the script form of the reference
//!   channel's page 800, whose rule table did the same.
//! - **801** is the same page with its note held back by
//!   [`LATE_TICKS`] of the page's clock. Every key on it passes the
//!   budgets of RULE-64 and RULE-65, so a test that passes on it measures
//!   nothing (DEC-8074 item 1).
//!
//! Nothing a page draws on a key is on the picture: the first change the
//! script makes after a key is the meter segment. So the first page the
//! decoder draws from the script's batch after the key is the level's.
#![allow(dead_code, reason = "each timed test uses part of this")]

use std::fmt::Write as _;
use std::path::Path;

use neoteletext_web::channel::{SETTINGS_FILE, TTI_EXTENSION};

/// The channel's folder under the folder served.
pub const CHANNEL: &str = "script-synthesizer";
/// The page that plays at once, and the page that plays late.
pub const PAGE: u16 = 0x800;
pub const LATE_PAGE: u16 = 0x801;
/// The key that plays the note (the stand-in interface's
/// `examples/timed_interface.rs`).
pub const KEY: char = 'a';
/// The note and how hard it is struck: middle C, MIDI key 60, at full
/// velocity, as the reference channel's page 800 played it.
pub const NOTE: u8 = 60;
pub const VELOCITY: u8 = 127;
/// How the decoder's and the trusted core's `local-midi` marks begin for
/// the page's note-on: MIDI's note-on on the first MIDI channel, in
/// hexadecimal, which a script device on the mixer's channel 0 sends
/// (script-api.md section 3.5.7, `Keys`).
pub const NOTE_ON_DETAIL: &str = "90";
/// The metered level at which a meter's lowest segment lights:
/// page-rules.md RULE-93's −36 decibels, on the 0 to 255 scale a script
/// watches (script-api.md section 3.5.8, RULE-32).
pub const LEVEL: u8 = 4;
/// The ticks the late page holds its note back: three of the page's
/// clock, 50 milliseconds at 60 a second. That is past RULE-64's 17
/// milliseconds and RULE-65's 45 for every key, whatever phase of the
/// tick the key falls in.
pub const LATE_TICKS: u8 = 3;
/// The row and column the meter's segment is drawn at, and what it is: a
/// word in a row of its own that nothing else on the page writes.
const METER_ROW: u8 = 12;
const METER_COLUMN: u8 = 1;
const METER_LIT: &str = "LEVEL";
/// The page's first sub-page, as the engine's TTI reader takes it.
const SUB_CODE: &str = "0000";
/// The scripts' names (script-api.md section 12.2: `NAME.js`).
const SCRIPT: &str = "synthesizer.js";
const LATE_SCRIPT: &str = "synthesizer-late.js";

/// The script of a page that holds its note back for `late_ticks`, 0 for
/// none. The script has no network (its manifest leaves `network` out),
/// so the trusted strip says only that the page takes keys.
fn script(late_ticks: u8) -> String {
    let lit_padding = " ".repeat(METER_LIT.len());
    format!(
        r#"/*! nt {{ "api": 3, "renderer": "teletext", "tick": 1, "keys": ["{KEY}"] }} */
// The timed tests' synthesizer (the browser's native/core/tests/script_synthesizer): {KEY} plays middle C on synth7
// while held, and a meter segment shows while the sound's metered level is at least {LEVEL}.
const synth = nt.sound.channels[0].start("synth7");
const level = nt.sound.channels[0].watch("level");
const late = {late_ticks};
let owed = -1;
let lit = false;
nt.addEventListener("keydown", (event) => {{
  if (event.key !== "{KEY}" || event.repeat) return;
  if (late === 0) synth.noteOn({NOTE}, {{ velocity: {VELOCITY} }});
  else owed = late;
}});
nt.addEventListener("keyup", (event) => {{
  if (event.key !== "{KEY}") return;
  owed = -1;
  synth.noteOff({NOTE});
}});
nt.addEventListener("tick", () => {{
  if (owed > 0) owed -= 1;
  if (owed === 0) {{
    owed = -1;
    synth.noteOn({NOTE}, {{ velocity: {VELOCITY} }});
  }}
  const now = level.value >= {LEVEL};
  if (now === lit) return;
  lit = now;
  nt.teletext.page.put({METER_ROW}, {METER_COLUMN}, lit ? "{METER_LIT}" : "{lit_padding}", {{ foreground: "green" }});
}});
"#
    )
}

/// A page file naming `script`, with a line saying what the page is.
fn page_file(page: u16, script: &str, says: &str) -> String {
    let mut file = format!("PN,{page:03X}{}\r\nSC,{SUB_CODE}\r\nJS,{script}\r\n", &SUB_CODE[2..]);
    writeln!(file, "OL,3,Hold {}: middle C on synth7, played by\r", KEY.to_ascii_uppercase()).unwrap();
    writeln!(file, "OL,4,{says}\r").unwrap();
    file
}

/// Writes the channel into `folder`/[`CHANNEL`].
pub fn write(folder: &Path) {
    let channel = folder.join(CHANNEL);
    std::fs::create_dir_all(&channel).unwrap();
    std::fs::write(channel.join(SETTINGS_FILE), format!("{{\"name\": \"Script synthesizer\", \"initial_page\": \"{PAGE:03X}\"}}\n")).unwrap();
    std::fs::write(channel.join(SCRIPT), script(0)).unwrap();
    std::fs::write(channel.join(LATE_SCRIPT), script(LATE_TICKS)).unwrap();
    std::fs::write(channel.join(format!("{PAGE:03X}{TTI_EXTENSION}")), page_file(PAGE, SCRIPT, "this page's own script.")).unwrap();
    std::fs::write(channel.join(format!("{LATE_PAGE:03X}{TTI_EXTENSION}")), page_file(LATE_PAGE, LATE_SCRIPT, "this page's script, late on purpose."))
        .unwrap();
}

/// Writes the channel into `folder` and serves `folder` on this computer;
/// gives the address of `page`.
pub fn serve(folder: &Path, page: u16) -> String {
    write(folder);
    let base = script_run::live::serve(folder).unwrap_or_else(|failure| panic!("the local server of {}: {failure:?}", folder.display()));
    format!("{base}{CHANNEL}/{page:03X}")
}
