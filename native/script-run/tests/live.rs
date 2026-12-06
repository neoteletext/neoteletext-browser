//! The live network (script-api.md section 16, "Answers the network":
//! `--network live` "through the real web client against a local server
//! it starts from `--serve DIR`", and `--network record FILE`): a page
//! whose script fetches files of its own channel, answered by the real
//! web client, the program `neoteletext-fetcher`, from the runner's own
//! server of the channel's folder.
//!
//! And `render` of a channel on the web (TODO-7650 step B6): its files,
//! its scripts and its sound files and stream fetched through the same web
//! client, while its script runs confined.
//!
//! The web client is a program of its own, started confined: these tests
//! need it built beside the runner (`cargo build -p neoteletext-fetcher`,
//! which a build of the whole workspace does) in a build folder the
//! system lets make a user namespace, and fail saying so without it.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PROGRAM: &str = env!("CARGO_BIN_EXE_neoteletext-script-run");

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages/lighthouse")
}

fn runner(arguments: &[&str]) -> Output {
    Command::new(PROGRAM).arg("run").args(arguments).output().unwrap()
}

fn said(output: &Output) -> String {
    format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

/// The page's own lines of a run's output, without their ticks: a live
/// answer comes when it comes.
fn page_lines(all: &str) -> Vec<String> {
    let mut lines: Vec<String> = all.lines().filter_map(|line| line.split_once(" page log ").map(|(_, text)| text.to_owned())).collect();
    lines.sort();
    lines
}

/// A live run fetches through the real web client from the runner's own
/// server; a recording of it is a network file whose replay, with no
/// socket and no web client, gives the page the same answers.
#[test]
fn a_live_run_fetches_from_the_served_folder_and_its_recording_replays() {
    let folder = folder();
    let folder = folder.to_str().unwrap();
    let recording = Path::new(env!("CARGO_TARGET_TMPDIR")).join("script-run-live-recording.txt");
    let _ = std::fs::remove_file(&recording);
    let output = runner(&[folder, "--ticks", "600", "--network", "record", recording.to_str().unwrap(), "--serve", folder]);
    let all = said(&output);
    assert_eq!(output.status.code(), Some(0), "{all}");
    assert!(all.contains("NOT confined (the live network is asked for)"), "{all}");
    let heard = page_lines(&all);
    assert_eq!(heard, ["light 200 application/json 12 white", "missing 404"], "{all}");
    assert!(all.contains("network: 2 requests, 0 unanswered") && all.contains("(live: not the same every run)"), "{all}");

    // The recording names the server's address, which the replay is told
    // is the channel's.
    let recorded = std::fs::read_to_string(&recording).unwrap();
    let address = recorded.lines().find_map(|line| line.strip_prefix("request fetch GET ")).and_then(|url| url.strip_suffix("light.json")).unwrap().to_owned();
    assert!(address.starts_with("http://127.0.0.1:") && recorded.contains("head 200") && recorded.contains("head 404"), "{recorded}");
    let replayed = runner(&[folder, "--ticks", "600", "--network", "replay", recording.to_str().unwrap(), "--channel-url", &address, "--unconfined"]);
    let all = said(&replayed);
    assert_eq!(replayed.status.code(), Some(0), "{all}");
    assert_eq!(page_lines(&all), heard, "{all}");
}

/// The loudest sample of a WAV file the runner wrote: 16-bit mono after a
/// 44-byte header.
fn loudest(wav: &[u8]) -> u16 {
    wav[44..].as_chunks::<2>().0.iter().map(|pair| i16::from_le_bytes(*pair).unsigned_abs()).max().unwrap_or(0)
}

/// `render https://.../NNN`: a channel on the web is read through the web
/// client, its `channel.ttx`, page file and script, a sound file and a
/// stream, so that the page is heard; its script runs confined, and its
/// fetches of its own channel's files are answered with the channel's
/// files, fetched the same way.
#[test]
fn render_reads_a_channel_on_the_web_through_the_web_client() {
    let channel = Path::new(env!("CARGO_TARGET_TMPDIR")).join("script-run-render-remote");
    let _ = std::fs::remove_dir_all(&channel);
    std::fs::create_dir_all(&channel).unwrap();
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages/audio-examples");
    for (from, name) in
        [(examples.clone(), "a14.js"), (examples.clone(), "jingles.ttau"), (examples, "radio.ttau"), (folder(), "lighthouse.js"), (folder(), "light.json")]
    {
        std::fs::copy(from.join(name), channel.join(name)).unwrap();
    }
    let write = |name: &str, text: &str| std::fs::write(channel.join(name), text).unwrap();
    write("channel.ttx", r#"{"name": "Harbour", "initial_page": "101", "scripts": {"pages": {"101": "a14.js", "102": "lighthouse.js"}}}"#);
    write("101.tti", "PN,10100\r\nSC,0000\r\nOL,4,SOUNDS\r\n");
    write("102.tti", "PN,10200\r\nSC,0000\r\nOL,4,LIGHT\r\n");
    let address = script_run::live::serve(&channel).unwrap();
    let audio = Path::new(env!("CARGO_TARGET_TMPDIR")).join("script-run-render-remote.wav");
    let render = |page: &str| {
        Command::new(PROGRAM).args(["render", &format!("{address}{page}"), "--length", "2s", "--audio", audio.to_str().unwrap()]).output().unwrap()
    };
    let output = render("101");
    let all = said(&output);
    assert_eq!(output.status.code(), Some(0), "{all}");
    assert!(all.contains("the run is confined as the script host is") && !all.contains("NOT confined"), "{all}");
    assert!(all.contains("runner note sound file jingles.ttau loaded") && all.contains("runner note stream radio.ttau opened at byte 0"), "{all}");
    assert!(loudest(&std::fs::read(&audio).unwrap()) > 0, "{all}");
    let output = render("102");
    let all = said(&output);
    assert_eq!(output.status.code(), Some(0), "{all}");
    assert_eq!(page_lines(&all), ["light 200 application/json 12 white", "missing 404"], "{all}");
}
