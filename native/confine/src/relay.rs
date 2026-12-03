//! A helper's standard error, relayed by its parent, on every desktop
//! (decision 100 item 1 and finding F-22 on Windows; finding P03-4 of the 3
//! December 2026 review, TODO-7597 section 1, on Linux and macOS). No
//! confined process holds the console or terminal the browser was started
//! from: on Windows a helper starts detached from any console, and on
//! Linux and macOS its standard error is a pipe, never the inherited
//! terminal, which it could otherwise make itself the foreground of
//! (`TIOCSPGRP`) and read what the user types next. What it reports on its
//! standard error comes to its parent through the pipe and goes on to the
//! parent's own, a line at a time, with its control characters removed, so
//! a helper cannot write a terminal's escape sequences either, some of
//! which have the terminal answer into its own input.

use std::io::{self, BufRead, BufReader, Read, Write};

/// The longest line passed on whole; a longer one goes on in pieces of
/// this length. Far longer than any line a helper reports.
const MAX_LINE: usize = 4096;
/// A relay's stack: it holds one line and a buffer, not the default 2 MB
/// for each of up to `broker::MAX_HELPERS` helpers.
const RELAY_STACK: usize = 64 * 1024;

/// Copies `pipe`, the parent's end of a helper's standard error, to the
/// parent's standard error on a thread of its own, which ends when the
/// helper and every copy of its end are gone.
///
/// # Errors
/// When the thread cannot be started.
pub(crate) fn relay(pipe: impl Read + Send + 'static) -> io::Result<()> {
    std::thread::Builder::new()
        .name(String::from("helper standard error"))
        .stack_size(RELAY_STACK)
        .spawn(move || pass_on(BufReader::new(pipe), &mut io::stderr()))
        .map(drop)
}

/// Passes `from`'s lines on to `to`, each cleaned and whole in one write,
/// until `from` ends. A write that fails loses that line only: the helper
/// is never held up by a full pipe.
fn pass_on(mut from: impl BufRead, to: &mut impl Write) {
    let mut line = Vec::new();
    loop {
        line.clear();
        match (&mut from).take(MAX_LINE as u64).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {
                let _ = to.write_all(clean(&line).as_bytes());
            }
        }
    }
}

/// A line as text with every control character removed but the tab, and
/// one line end.
fn clean(line: &[u8]) -> String {
    let mut text: String = String::from_utf8_lossy(line).chars().filter(|character| *character == '\t' || !character.is_control()).collect();
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a helper writes reaches the broker as text: an escape sequence
    /// (here a request for the cursor's place, which a terminal answers
    /// into its input) loses its control characters, and a line longer
    /// than the bound goes on in pieces.
    #[test]
    fn lines_go_on_without_their_control_characters() {
        let long = "x".repeat(MAX_LINE + 10);
        let written = format!("neoteletext-decoder: confined\r\n\u{1b}[6n\u{7}tab\there\u{9b}6n\n{long}\nno line end");
        let mut passed = Vec::new();
        pass_on(written.as_bytes(), &mut passed);
        let passed = String::from_utf8(passed).unwrap();
        let expected = format!("neoteletext-decoder: confined\n[6ntab\there6n\n{}\n{}\nno line end\n", "x".repeat(MAX_LINE), "x".repeat(10));
        assert_eq!(passed, expected);
    }
}
