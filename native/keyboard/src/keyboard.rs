//! The phone keyboard itself: the instance, the QR, pairing and the keys.

use std::io::{self, BufReader, BufWriter, Write};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;

use neoteletext_input::session::Limiter;
use neoteletext_qrkeyboard::config::{Layout, ScreenConfig};
use neoteletext_qrkeyboard::net::Waker;
use neoteletext_qrkeyboard::qr::{Correction, Matrix};
use neoteletext_qrkeyboard::screen::{Event, Screen};
use neoteletext_web::proxy::Proxy;
use protocol::keyboard::{FromKeyboard, MAX_PHONE_TEXT, PhoneState, Qr, ToKeyboard, read_to_keyboard, write_to_core};
use protocol::local_access::{FLAG as LOCAL_FLAG, LocalAccess};

/// What the phone shows as the screen's name.
const NAME: &str = "NeoTeletext";
/// A dropped phone keeps the browser for at most this long (requirement
/// 18.9), not qrkeyboard's default five minutes.
const REJOIN_SECONDS: u32 = 30;

/// The QR's modules, one bit each.
fn qr(matrix: &Matrix) -> Qr {
    let size = matrix.size;
    let mut bits = vec![0_u8; size.saturating_mul(size).div_ceil(8)];
    for y in 0..size {
        for x in 0..size {
            if matrix.dark(x, y) {
                let index = y.saturating_mul(size).saturating_add(x);
                if let Some(byte) = bits.get_mut(index / 8) {
                    *byte |= 0x80 >> (index % 8);
                }
            }
        }
    }
    Qr { size, bits }
}

/// The milliseconds the rate limit counts, from the process's start.
fn clock(started: Instant) -> u32 {
    u32::try_from(started.elapsed().as_millis() & u128::from(u32::MAX)).unwrap_or(0)
}

/// Writes `message` to the trusted core.
fn send(output: &mut BufWriter<io::StdoutLock<'_>>, message: &FromKeyboard) -> Result<(), String> {
    write_to_core(output, message).map_err(|error| error.to_string())
}

/// Watches the trusted core's pipe for its Finish, or its end: whether
/// Finish was asked is sent on the channel returned.
///
/// It is watched from the start (finding F-26): reaching the relay can
/// take as long as the relay likes, and closing the pipe must end this
/// process meanwhile, so the core never waits on it. Once the screen
/// exists, `waker` holds its waker: the watcher wakes its wait (the
/// engine's E.106) and the loop ends the session; before then there is
/// no session, and the process ends at once.
fn watch_input(waker: Arc<Mutex<Option<Waker>>>) -> mpsc::Receiver<bool> {
    let (finish, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let mut input = BufReader::new(io::stdin().lock());
        let finish_asked = matches!(read_to_keyboard(&mut input), Ok(Some(ToKeyboard::Finish)));
        let _ = finish.send(finish_asked);
        match waker.lock().ok().and_then(|mut slot| slot.take()) {
            Some(waker) => waker.wake(),
            None => std::process::exit(0),
        }
    });
    finished
}

/// The phone's text as it goes to the channel: cut to what a message
/// carries at a character's boundary, without control characters, and
/// only as far as the rate allows, a character of text a unit.
fn printable(text: &str, limiter: &mut Limiter, started: Instant) -> String {
    let end = (0..=text.len().min(MAX_PHONE_TEXT)).rev().find(|&end| text.is_char_boundary(end)).unwrap_or(0);
    text.get(..end).unwrap_or_default().chars().filter(|character| !character.is_control()).take_while(|_| limiter.allow(clock(started), false)).collect()
}

/// A bulk key, such as Backspace, is that many presses, within the rate.
fn press(output: &mut BufWriter<io::StdoutLock<'_>>, key: &str, count: usize, limiter: &mut Limiter, started: Instant) -> Result<(), String> {
    for _ in 0..count {
        if !limiter.allow(clock(started), false) {
            break;
        }
        send(output, &FromKeyboard::Key { down: true, name: key.to_owned() })?;
        send(output, &FromKeyboard::Key { down: false, name: key.to_owned() })?;
    }
    Ok(())
}

fn run(relay: &str, pin: bool, local: Option<&LocalAccess>, proxy: Option<&Proxy>) -> Result<(), String> {
    let mut output = BufWriter::new(io::stdout().lock());
    send(&mut output, &FromKeyboard::State(PhoneState::Preparing))?;
    let waker: Arc<Mutex<Option<Waker>>> = Arc::new(Mutex::new(None));
    let finished = watch_input(Arc::clone(&waker));
    let config = ScreenConfig { name: NAME.into(), layout: Layout::Terminal, pin, rejoin_seconds: Some(REJOIN_SECONDS) };
    // Every relay connection through the engine's connector, by the one
    // rule: nothing local without the list (DEC-7466), and the proxy's
    // name resolved now, once (DEC-637 version 4 item 3).
    let connector = match neoteletext_transport::SystemConnector::new(local.map(LocalAccess::list), proxy) {
        Ok(connector) => Arc::new(connector),
        Err(error) => {
            send(&mut output, &FromKeyboard::State(PhoneState::Finished))?;
            return Err(format!("no phone keyboard: the proxy: {error}"));
        }
    };
    let mut screen = match Screen::create(relay, config, connector) {
        Ok(screen) => screen,
        Err(error) => {
            send(&mut output, &FromKeyboard::State(PhoneState::Finished))?;
            return Err(format!("no phone keyboard: {}", reason(&error)));
        }
    };
    *waker.lock().map_err(|_| "the input watcher stopped")? = Some(screen.waker());
    let matrix = Matrix::new(&screen.join().url, Correction::Medium).map_err(|error| error.to_string())?;
    send(&mut output, &FromKeyboard::Join { qr: qr(&matrix), pin: screen.join().pin.clone() })?;
    let started = Instant::now();
    let mut limiter = Limiter::new();
    loop {
        if let Ok(asked) = finished.try_recv() {
            if asked {
                let _ = screen.finish();
                send(&mut output, &FromKeyboard::State(PhoneState::Finished))?;
            } else {
                screen.close();
            }
            return Ok(());
        }
        // What the last events produced goes before waiting.
        output.flush().map_err(|error| error.to_string())?;
        let events = screen.wait(None).map_err(|error| reason(&error))?;
        for event in events {
            let message = match event {
                Event::Scan => FromKeyboard::State(PhoneState::Scan),
                Event::Connected => FromKeyboard::State(PhoneState::Connected),
                Event::Disconnected(_) => FromKeyboard::State(PhoneState::Waiting),
                Event::PinFailed(left) => FromKeyboard::State(PhoneState::PinFailed(u8::try_from(left).unwrap_or(u8::MAX))),
                Event::Locked => FromKeyboard::State(PhoneState::Locked),
                Event::Finished => {
                    send(&mut output, &FromKeyboard::State(PhoneState::Finished))?;
                    return Ok(());
                }
                // At most 120 input units a second, a character of text
                // each, and never a key-up dropped (REQ-INT-109).
                Event::Down(name) if limiter.allow(clock(started), false) => FromKeyboard::Key { down: true, name },
                Event::Up(name) if limiter.allow(clock(started), true) => FromKeyboard::Key { down: false, name },
                Event::Text(text) => {
                    let printable = printable(&text, &mut limiter, started);
                    if printable.is_empty() {
                        continue;
                    }
                    FromKeyboard::Text(printable)
                }
                Event::Special { key, count } => {
                    press(&mut output, key, count, &mut limiter, started)?;
                    continue;
                }
                Event::Down(_) | Event::Up(_) => continue,
            };
            send(&mut output, &message)?;
        }
    }
}

/// Why the relay failed, as this process prints it on its one line, which
/// the trusted core logs. A TLS failure is one fixed sentence (finding
/// F-40): the TLS library's text can carry the names a presented
/// certificate holds, which a hostile network chooses.
fn reason(error: &neoteletext_qrkeyboard::Error) -> String {
    match error {
        neoteletext_qrkeyboard::Error::Tls(_) => TLS_REFUSED.to_owned(),
        other => other.to_string(),
    }
}

/// What a TLS failure with the relay is reported as: a certificate that
/// does not verify is the usual cause, and a hard stop (requirement 7.11).
const TLS_REFUSED: &str = "TLS with the relay failed: its certificate was refused or the connection broke";

/// What the trusted core started the keyboard with: `[relay] [--pin]
/// [--allow-local-ips=LIST] [--proxy URL]`. The proxy is given only at the
/// start, as a fetcher's is (requirement 19.12); the local access only
/// with a test's own relay, and only when the browser was started with
/// the flag (decision 100, DEC-7466).
struct Arguments {
    relay: String,
    pin: bool,
    local: Option<LocalAccess>,
    proxy: Option<Proxy>,
}

fn arguments(given: impl IntoIterator<Item = String>) -> Result<Arguments, String> {
    let mut read = Arguments { relay: neoteletext_qrkeyboard::RELAY.to_owned(), pin: false, local: None, proxy: None };
    let mut given = given.into_iter();
    while let Some(argument) = given.next() {
        if let Some(list) = argument.strip_prefix(LOCAL_FLAG).and_then(|rest| rest.strip_prefix('=')) {
            if read.local.is_some() {
                return Err(format!("{LOCAL_FLAG} is given once"));
            }
            read.local = Some(LocalAccess::parse([list])?);
            continue;
        }
        match argument.as_str() {
            "--pin" => read.pin = true,
            "--proxy" => read.proxy = Some(Proxy::parse(&given.next().ok_or("--proxy needs an address")?).map_err(|error| error.to_string())?),
            other if other.starts_with("--") => return Err(format!("{other}: not understood")),
            _ => read.relay = argument,
        }
    }
    Ok(read)
}

/// Runs the phone keyboard until the trusted core ends it.
pub fn main() -> ExitCode {
    // First, before any thread: the network and nothing else. What
    // confined it is not printed: this process prints one thing, why it
    // stopped (REQ-INT-137).
    match confine::apply(confine::Role::Keyboard, None)
        .map(drop)
        .and_then(|()| arguments(std::env::args().skip(1)))
        .and_then(|read| run(&read.relay, read.pin, read.local.as_ref(), read.proxy.as_ref()))
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("neoteletext-keyboard: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test")]
mod tests {
    use super::*;

    fn read(given: &[&str]) -> Result<Arguments, String> {
        arguments(given.iter().map(|&argument| argument.to_owned()))
    }

    /// Finding F-40: a TLS failure is printed as a fixed sentence, never
    /// with the names a presented certificate carries.
    #[test]
    fn a_tls_failure_names_nothing_from_the_certificate() {
        use neoteletext_qrkeyboard::Error;
        let presented = Error::Tls("invalid peer certificate: NotValidForName: \"attacker.example\", \"Evil Corp CA\"".into());
        let said = reason(&presented);
        assert!(!said.contains("attacker.example") && !said.contains("Evil Corp"), "{said}");
        assert_eq!(reason(&Error::Status(503)), "the relay answered 503", "other failures say what they said");
    }

    /// Requirement 19.12: the proxy comes only as an argument at the start.
    #[test]
    fn the_keyboard_reads_its_relay_pin_and_proxy() {
        let plain = read(&[]).unwrap();
        assert_eq!((plain.relay.as_str(), plain.pin, plain.proxy.is_none()), (neoteletext_qrkeyboard::RELAY, false, true));
        let given = read(&["wss://relay.example/", "--pin", "--proxy", "socks5://127.0.0.1:1080"]).unwrap();
        assert_eq!((given.relay.as_str(), given.pin), ("wss://relay.example/", true));
        let proxy = given.proxy.unwrap();
        assert_eq!((proxy.host.as_str(), proxy.port), ("127.0.0.1", 1080));
        assert!(read(&["--proxy"]).is_err());
        assert!(read(&["--proxy", "ftp://p.example:21"]).is_err());
        assert!(read(&["--other"]).is_err());
    }

    /// DEC-7466: the keyboard reaches nothing local unless it is started
    /// with the list, which it reads once, as a fetcher does.
    #[test]
    fn the_keyboard_reads_its_local_access_once() {
        assert!(read(&[]).unwrap().local.is_none(), "nothing local without the list");
        let given = read(&["http://127.0.0.1:9/", "--allow-local-ips=127.0.0.1"]).unwrap();
        assert!(given.local.unwrap().allows("127.0.0.1".parse().unwrap()));
        assert!(read(&["--allow-local-ips=127.0.0.1", "--allow-local-ips=::1"]).is_err(), "given once");
        assert!(read(&["--allow-local-ips=printer.example"]).is_err(), "a name is no item");
    }
}
