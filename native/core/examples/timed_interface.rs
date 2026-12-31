//! A stand-in for the interface process, for the timed test between the
//! browser's real processes (`tests/timed_processes.rs`; neoteletext-common's
//! `docs/page-rules.md` RULE-66, REQ-6535), on a page whose script takes
//! the key (DEC-8074). Built only with the feature
//! `timed-test`, and never shipped: the test puts it where the broker
//! looks for the interface, so that the broker, the trusted core, the
//! decoder, the sound helper and its instrument process run as they
//! ship, confined, on their real pipes, with no window and no display.
//!
//! It speaks the interface's protocol on the pipes the broker gave it: it
//! reports the page the trusted core shows as opened and visible, waits
//! until the core says keys go to that page, and then presses the key A,
//! holding each press a moment, at random phases of the decoder's tick and
//! of the output device's buffer. The page's script claims the key, so the
//! trusted core says keys go to the page once the script's claim is in. It reads everything the core sends, so
//! that the core never waits on a full pipe. After the last key it ends,
//! and the browser ends with it. The interface's own part of the path,
//! reading the key from the system, is not timed: the test's clock starts
//! where the key enters the trusted core.

#![allow(clippy::print_stderr, reason = "a stand-in for a test, which says on standard error why it ended")]

use std::io::{BufReader, BufWriter, Write};
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use interface_core::canvas::PageKey;
use neoteletext_input::event::{Action, KeyCode};
use protocol::interaction::{InputIntent, Intent};
use protocol::{ToCore, ToInterface, read_from_core, write_to_core};

#[path = "../tests/latency_rules/mod.rs"]
mod latency_rules;

/// The key the page plays its note on (the test channel's pages 800 and
/// 801, `tests/script_synthesizer`).
const KEY: char = 'a';
/// How long the core may take to show the page and to say keys go to it.
const READY_WITHIN: Duration = Duration::from_secs(30);
/// After keys go to the page, the time for its local sound to start: the
/// instrument process makes the instrument within a second (the sound
/// helper's link's start deadline), and the output device changes to its
/// small buffer (RULE-97).
const SETTLE: Duration = Duration::from_secs(2);
/// How long each key is held, longer than RULE-65's 45 milliseconds to the
/// level's meter segment, so that the note is still sounding when its
/// level is checked.
const HOLD: Duration = Duration::from_millis(100);
/// The silence after a key is let go, so that the note has ended and its
/// metered level fallen below the meter's lowest segment before the next
/// key, whose segment the page's script then draws again.
const REST: Duration = Duration::from_millis(250);
/// The random part of the rest, longer than a tick of the decoder's clock
/// (16.7 milliseconds) and than a device buffer (5.3 at 256 frames), so
/// that the keys fall at random phases of both (RULE-66).
const JITTER_MICROSECONDS: u64 = 20_000;
/// A 64-bit linear congruential generator's multiplier and increment
/// (Knuth, MMIX), with a fixed seed, as the test between threads uses.
const MULTIPLIER: u64 = 6_364_136_223_846_793_005;
const INCREMENT: u64 = 1_442_695_040_888_963_407;
const SEED: u64 = 0x2545_F491_4F6C_DD1D;
/// The generator's high bits, the well-mixed ones.
const RANDOM_SHIFT: u32 = 33;

/// What the reader of the core's pipe tells the presser.
enum Heard {
    /// The core shows this page in the active tab.
    Show(PageKey),
    /// Keys go to this page now.
    Ready(PageKey),
    /// The core's pipe ended or broke.
    Ended(String),
}

/// Reads everything the trusted core sends, telling the presser of a page
/// shown and of keys going to it.
fn hear(heard: &mpsc::Sender<Heard>) {
    let mut input = BufReader::new(std::io::stdin().lock());
    loop {
        let told = match read_from_core(&mut input) {
            Ok(Some(ToInterface::Show(key))) => Heard::Show(key),
            Ok(Some(ToInterface::Typing(typing))) if typing.on && typing.keys => Heard::Ready(PageKey { channel: typing.channel, page: typing.page }),
            Ok(Some(_)) => continue,
            Ok(None) => Heard::Ended(String::from("the trusted core closed the pipe")),
            Err(error) => Heard::Ended(format!("the trusted core's message was refused: {error}")),
        };
        let ended = matches!(told, Heard::Ended(_));
        if heard.send(told).is_err() || ended {
            return;
        }
    }
}

/// Writes `message` to the trusted core at once.
fn send(output: &mut impl Write, message: &ToCore) -> Result<(), String> {
    write_to_core(output, message).map_err(|error| format!("cannot write to the trusted core: {error}"))?;
    output.flush().map_err(|error| format!("cannot write to the trusted core: {error}"))
}

/// A press or a release of [`KEY`] on `page`, as the interface sends one.
fn key(page: PageKey, action: Action) -> ToCore {
    let text = (action == Action::Press).then(|| String::from(KEY));
    ToCore::Input(InputIntent { key: page, intent: Intent::Key { action, key: KeyCode::Character(KEY), mods: 0, text, base: None } })
}

/// Waits for what `wanted` picks out of what the core says, until
/// [`READY_WITHIN`] from `since`.
fn wait_for<T>(heard: &mpsc::Receiver<Heard>, since: Instant, wanted: impl Fn(&Heard) -> Option<T>) -> Result<T, String> {
    loop {
        let left = (since + READY_WITHIN).saturating_duration_since(Instant::now());
        match heard.recv_timeout(left) {
            Ok(Heard::Ended(reason)) => return Err(reason),
            Ok(told) => {
                if let Some(found) = wanted(&told) {
                    return Ok(found);
                }
            }
            Err(_) => return Err(format!("nothing awaited came within {READY_WITHIN:?}")),
        }
    }
}

fn run() -> Result<(), String> {
    let (tell, heard) = mpsc::channel();
    std::thread::spawn(move || hear(&tell));
    let mut output = BufWriter::new(std::io::stdout().lock());
    let started = Instant::now();
    // The page the address names, shown, then opened and visible, as the
    // interface reports a page it draws.
    let page = wait_for(&heard, started, |told| if let Heard::Show(key) = told { Some(*key) } else { None })?;
    send(&mut output, &ToCore::Opened(Some(page)))?;
    send(&mut output, &ToCore::Visible(vec![page]))?;
    wait_for(&heard, started, |told| matches!(told, Heard::Ready(ready) if *ready == page).then_some(()))?;
    std::thread::sleep(SETTLE);
    let mut random = SEED;
    for _ in 0..latency_rules::WARM_UP_KEYS + latency_rules::KEYS {
        random = random.wrapping_mul(MULTIPLIER).wrapping_add(INCREMENT);
        std::thread::sleep(REST + Duration::from_micros((random >> RANDOM_SHIFT) % JITTER_MICROSECONDS));
        protocol::timed_test::mark("interface", "key-sent", Instant::now(), format_args!(""));
        send(&mut output, &key(page, Action::Press))?;
        std::thread::sleep(HOLD);
        send(&mut output, &key(page, Action::Release))?;
    }
    // The last note's sound and level, before the pipe closes and the
    // browser ends.
    std::thread::sleep(REST);
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("timed interface: {error}");
            ExitCode::FAILURE
        }
    }
}
