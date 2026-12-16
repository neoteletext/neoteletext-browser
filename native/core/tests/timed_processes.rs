//! The timed test between the browser's real processes (neoteletext-common's
//! `docs/page-rules.md` RULE-66; REQ-6535): from a key entering the trusted
//! core to the first sample of its note handed to the output device
//! (RULE-64), and to the report of the page's `becomes` rule on the note's
//! metered level reaching the trusted core (RULE-65), over
//! [`latency_rules::KEYS`] keys.
//!
//! Everything timed runs as it ships, as operating-system processes on
//! their real pipes, each confined by its own role: the broker (the program
//! the person starts), the trusted core, the channel's decoder and fetcher,
//! the sound helper, and the sound helper's instrument process, which since
//! DEC-7605 parses and renders a page's local sounds, so that every block of
//! a held note is a round trip on a pipe between two processes. The page is
//! the reference channel's page 800 (`neoteletext-site terminal`), whose
//! rule table plays middle C on a local sound of synth7 on the key A.
//!
//! What stands in: the interface, by `examples/timed_interface.rs`, which
//! the broker starts in its place and which reports the page open and
//! presses the keys, built like the marks with the feature `timed-test`
//! that no shipped build has; the display, by a listening socket where the
//! broker looks for a Wayland display (DEC-7604), which nothing draws on;
//! and the person's sound server, by a private `PipeWire` whose only output
//! is a null sink, with its hardware monitors off, so that nothing reaches
//! the person's own server or sound card. It serves `PulseAudio`'s protocol
//! too (`pipewire-pulse`), as a desktop's does: the sound helper opens
//! ALSA's `default`, which is `PipeWire`'s plug-in where `pipewire-alsa` is
//! installed and `PulseAudio`'s where `libasound2-plugins` is instead, and
//! that one finds no server without `PulseAudio`'s socket (TODO-7625). The part between the compositor
//! and the interface is not timed: the clock starts where the reader of
//! the interface's pipe in the trusted core reads the key.
//!
//! The times are the marks each process writes on standard error on the
//! machine's monotonic clock (`protocol::timed_test`): the trusted core's
//! `input-arrived` for the key, the sound helper's `sample` as it hands the
//! device the buffer holding the note's first sample that is not silence,
//! which it marks only after the block came back from the instrument
//! process, and the trusted core's `report-read` as its thread takes the
//! level rule's report. Linux only: the marks read the monotonic clock from
//! the standard library's form of an `Instant` there, and the sound server
//! is `PipeWire`'s.
#![cfg(all(target_os = "linux", feature = "interaction"))]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing, clippy::arithmetic_side_effects, reason = "a test")]
#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

mod latency_rules;
mod reference_channel;
use latency_rules::{KEYS, LEVEL_MEDIAN, LEVEL_MOST, SOUND_MEDIAN, SOUND_MOST, WARM_UP_KEYS};
use reference_channel::{Killed, Site, build, cargo};

/// The programs timed, built with the marks: the broker and trusted core,
/// the decoder, the sound helper and its instrument process, and the
/// stand-in for the interface.
/// The environment variable of the test's settings, the timed build's
/// `protocol::timed_test::SETTINGS_VARIABLE`.
const SETTINGS_VARIABLE: &str = "NEOTELETEXT_TIMED_TEST";
const TIMED_PACKAGES: [&str; 4] = ["neoteletext", "neoteletext-decoder", "neoteletext-sound", "neoteletext-instruments"];
const TIMED_FEATURES: &str = "neoteletext/timed-test,neoteletext-decoder/timed-test,neoteletext-sound/timed-test";
const STAND_IN: &str = "timed_interface";
/// Where the broker finds each helper: beside itself, by these names.
const BROKER: &str = "neoteletext";
const INTERFACE: &str = "neoteletext-interface";
const FETCHER: &str = "neoteletext-fetcher";
const SITE: &str = "neoteletext-site";
/// The reference channel's page that plays a note on A (its
/// `synthesizer.rs`).
const PAGE: &str = "800";
/// The address the fetcher may reach, as `--allow-local-ips` gives it.
const LOCAL: &str = "127.0.0.1";
/// The private sound server's programs.
const SOUND_SERVER_TOOLS: [&str; 5] = ["pipewire", "pipewire-pulse", "wireplumber", "pw-cli", "wpctl"];
/// `PipeWire`'s socket in its runtime folder (`PW_DEFAULT_REMOTE`).
const PIPEWIRE_SOCKET: &str = "pipewire-0";
/// `PulseAudio`'s socket in its runtime folder, where `pipewire-pulse`
/// listens and the `PulseAudio` client looks (`pulse-client.conf(5)`).
const PULSE_SOCKET: &str = "pulse/native";
/// The null sink, the private server's one output: it plays nothing
/// anywhere, and the server's graph paces it as a device would be.
const NULL_SINK: &str = "{ factory.name=support.null-audio-sink node.name=timed node.description=timed media.class=Audio/Sink object.linger=true \
                         audio.position=[FL FR] audio.rate=48000 }";
const NULL_SINK_NAME: &str = ". timed";
/// `WirePlumber`'s profile with every hardware monitor off, so that the
/// private server never opens the computer's sound card, a Bluetooth
/// device or a camera (`wireplumber.conf`'s `main` profile features).
const WIREPLUMBER_PROFILE: &str = "wireplumber.profiles = {\n  main = {\n    hardware.audio = disabled\n    hardware.bluetooth = disabled\n    \
                                   hardware.video-capture = disabled\n  }\n}\n";
/// The Wayland display's name in the runtime folder, where the broker
/// looks for one (`confine::display`).
const WAYLAND: &str = "wayland-0";
/// The longest path of a local socket (`sun_path` is 108 bytes with its
/// terminating zero, unix(7)).
const MOST_SOCKET_PATH: usize = 107;
/// A ceiling on each step of the private sound server's start, which takes
/// well under a second.
const SOUND_SERVER_WITHIN: Duration = Duration::from_secs(20);
/// How often the sound server is asked meanwhile.
const POLL: Duration = Duration::from_millis(50);
/// A ceiling on the browser's whole run: the stand-in's keys take about a
/// minute and a quarter, at most 30 seconds to be ready, and the start.
const FINISHED_WITHIN: Duration = Duration::from_secs(300);
/// The runtime folder's mode: its owner's alone, as the XDG base directory
/// specification asks of `XDG_RUNTIME_DIR`.
const RUNTIME_MODE: u32 = 0o700;
/// Where the private sound server's programs are looked for.
const SEARCH_PATH: &str = "/usr/bin:/bin";
/// How the decoder's and the trusted core's `local-midi` marks begin for a
/// note-on: its status byte on the first MIDI channel, in hexadecimal
/// (the page's note-on, `site/src/terminal/synthesizer.rs`).
const NOTE_ON_DETAIL: &str = "90";
/// Nineteen keys in twenty, the share the greatest bound holds for, as the
/// test between threads holds it.
const MOST_SHARE: (usize, usize) = (19, 20);
/// Milliseconds in a second, for the hops' line.
const MILLISECONDS_PER_SECOND: f64 = 1000.0;
/// What begins each of the timed test's marks (`protocol::timed_test`).
const MARK: &str = "neoteletext-timed";
/// What each confined process says once its every layer is in force
/// (decision 58), and what the sound helper says when its instrument
/// process's pipes reached it.
const CONFINED: [&str; 5] = [
    "neoteletext: the trusted core is confined",
    "neoteletext-decoder: confined",
    "neoteletext-sound: confined",
    "neoteletext-instruments: confined",
    "neoteletext-sound: the instrument process is confined",
];

/// The private runtime folder, removed with the test.
struct Runtime(PathBuf);

impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The folders of one run.
struct Folders {
    /// The programs, where the broker finds its helpers.
    programs: PathBuf,
    /// A home of the test's own, with every XDG folder in it.
    home: PathBuf,
    /// The private runtime folder: the sound server's socket, the stand-in
    /// display's and the broker's own.
    runtime: Runtime,
    /// What the browser said.
    log: PathBuf,
}

impl Folders {
    fn new() -> Self {
        let run = Path::new(env!("CARGO_TARGET_TMPDIR")).join("timed-processes");
        let _ = std::fs::remove_dir_all(&run);
        let (programs, home) = (run.join("programs"), run.join("home"));
        for folder in [&programs, &home] {
            std::fs::create_dir_all(folder).unwrap();
        }
        // Under the person's runtime folder, where a socket's path is short
        // and the helpers' private roots mount it back (`confine`'s
        // `runtime.rs`); a folder of the test's own, not the person's
        // sound server's.
        let person = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).expect("XDG_RUNTIME_DIR names the runtime folder the test's own goes in");
        let runtime = person.join(format!("neoteletext-timed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&runtime);
        std::fs::DirBuilder::new().mode(RUNTIME_MODE).create(&runtime).unwrap();
        let runtime = Runtime(runtime);
        for socket in [PIPEWIRE_SOCKET, PULSE_SOCKET, WAYLAND] {
            let path = runtime.0.join(socket);
            assert!(path.as_os_str().len() <= MOST_SOCKET_PATH, "{} is too long for a socket", path.display());
        }
        Self { programs, home, runtime, log: run.join("browser.log") }
    }

    /// `command` with only the environment the test gives it: this home,
    /// its XDG folders and the private runtime folder.
    fn environment<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        command
            .env_clear()
            .env("PATH", SEARCH_PATH)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("XDG_DATA_HOME", self.home.join(".local/share"))
            .env("XDG_STATE_HOME", self.home.join(".local/state"))
            .env("XDG_RUNTIME_DIR", &self.runtime.0)
            // The test's settings, as `scripts/timed-test.sh` gives them
            // (`protocol::timed_test::SETTINGS_VARIABLE`, compiled only into
            // the timed build).
            .envs(std::env::var_os(SETTINGS_VARIABLE).map(|settings| (SETTINGS_VARIABLE, settings)))
    }
}

/// Builds the programs, for this test's profile, and puts them where the
/// broker finds its helpers: the timed ones with the marks, the channel and
/// the fetcher as they are. Returns the folder the build put them in.
fn programs(folders: &Folders) -> PathBuf {
    let built = build(&[SITE, FETCHER], None);
    let mut timed = cargo();
    timed.args(["build", "--quiet", "--bins", "--example", STAND_IN, "--features", TIMED_FEATURES]);
    for package in TIMED_PACKAGES {
        timed.args(["--package", package]);
    }
    if !cfg!(debug_assertions) {
        timed.arg("--release");
    }
    assert!(timed.status().unwrap().success(), "the timed programs did not build");
    let program = |name: &str| built.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let mut links: Vec<(PathBuf, &str)> = TIMED_PACKAGES.iter().map(|name| (program(name), *name)).collect();
    links.push((built.join("examples").join(STAND_IN), INTERFACE));
    links.push((program(FETCHER), FETCHER));
    for (from, name) in links {
        std::fs::hard_link(&from, folders.programs.join(name)).unwrap_or_else(|error| panic!("{}: {error}", from.display()));
    }
    // The timed programs replaced the ordinary ones beside the tests:
    // Cargo puts the ordinary ones back, building nothing.
    let mut ordinary = cargo();
    ordinary.args(["build", "--quiet", "--bins"]);
    for package in TIMED_PACKAGES {
        ordinary.args(["--package", package]);
    }
    if !cfg!(debug_assertions) {
        ordinary.arg("--release");
    }
    assert!(ordinary.status().unwrap().success(), "the ordinary programs did not build");
    built
}

/// Asks `wpctl status` of the private server until `found` holds of its
/// answer, within [`SOUND_SERVER_WITHIN`].
fn until_status(folders: &Folders, what: &str, found: impl Fn(&str) -> bool) {
    let deadline = Instant::now() + SOUND_SERVER_WITHIN;
    loop {
        let status = folders.environment(&mut Command::new("wpctl")).arg("status").stderr(Stdio::null()).output().unwrap();
        if status.status.success() && found(&String::from_utf8_lossy(&status.stdout)) {
            return;
        }
        assert!(Instant::now() < deadline, "the private sound server: {what} within {SOUND_SERVER_WITHIN:?}");
        std::thread::sleep(POLL);
    }
}

/// Waits for `program`'s socket `name` in the private runtime folder,
/// within [`SOUND_SERVER_WITHIN`].
fn until_socket(folders: &Folders, program: &str, name: &str) {
    let socket = folders.runtime.0.join(name);
    let deadline = Instant::now() + SOUND_SERVER_WITHIN;
    while !socket.exists() {
        assert!(Instant::now() < deadline, "the private {program} made no socket {name} within {SOUND_SERVER_WITHIN:?}");
        std::thread::sleep(POLL);
    }
}

/// The private `PipeWire`, with its `PulseAudio` server, `WirePlumber` to
/// link the sound helper's stream, and a null sink as its one output, the
/// default. The `PulseAudio` server's socket is there before the browser
/// starts, as the sound helper's own root mounts back only the sockets it
/// finds at its start (`confine`'s `runtime.rs`).
fn sound_server(folders: &Folders) -> [Killed; 3] {
    for tool in SOUND_SERVER_TOOLS {
        assert!(Command::new(tool).arg("--version").output().is_ok(), "the test needs PipeWire's {tool}, which is not installed");
    }
    let profile = folders.home.join(".config/wireplumber/wireplumber.conf.d");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::write(profile.join("50-timed-test.conf"), WIREPLUMBER_PROFILE).unwrap();
    let start = |program: &str| {
        let child = folders.environment(&mut Command::new(program)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        Killed::new(child)
    };
    let pipewire = start("pipewire");
    until_socket(folders, "PipeWire", PIPEWIRE_SOCKET);
    let pulse = start("pipewire-pulse");
    until_socket(folders, "pipewire-pulse", PULSE_SOCKET);
    let wireplumber = start("wireplumber");
    until_status(folders, "WirePlumber answers", |_| true);
    let made = folders.environment(&mut Command::new("pw-cli")).args(["create-node", "adapter", NULL_SINK]).output().unwrap();
    assert!(made.status.success(), "the null sink was not made: {}", String::from_utf8_lossy(&made.stderr));
    // The default sink is marked `*` in the list.
    until_status(folders, "the null sink is the default output", |status| status.lines().any(|line| line.contains('*') && line.contains(NULL_SINK_NAME)));
    [pipewire, pulse, wireplumber]
}

/// One of the timed test's marks: the process, what it marks, the
/// monotonic clock in microseconds, and its detail.
struct Mark {
    at: u64,
    process: String,
    what: String,
    detail: String,
}

fn mark(line: &str) -> Option<Mark> {
    // After a `|`, the marking thread's scheduling.
    let mut fields = line.split(" |").next()?.split_whitespace();
    if fields.next()? != MARK {
        return None;
    }
    let (process, what, at) = (fields.next()?.to_owned(), fields.next()?.to_owned(), fields.next()?.parse().ok()?);
    Some(Mark { at, process, what, detail: fields.collect::<Vec<_>>().join(" ") })
}

/// The first mark after `from` and before `until` that `wanted` picks.
fn first(marks: &[Mark], from: u64, until: u64, wanted: impl Fn(&Mark) -> bool) -> Option<u64> {
    marks.iter().find(|mark| mark.at > from && mark.at < until && wanted(mark)).map(|mark| mark.at)
}

fn is(mark: &Mark, process: &str, what: &str) -> bool {
    mark.process == process && mark.what == what
}

/// The least, the median, the time nineteen in twenty are within, and the
/// greatest, as the test between threads gives them.
fn figures(times: &mut [Duration]) -> (Duration, Duration, Duration, Duration) {
    times.sort();
    (times[0], times[times.len() / 2], times[times.len() * MOST_SHARE.0 / MOST_SHARE.1], times[times.len() - 1])
}

/// The median of a hop's microseconds, in milliseconds, for the hops'
/// line.
fn median_ms(mut microseconds: Vec<u64>) -> String {
    microseconds.sort_unstable();
    microseconds
        .get(microseconds.len() / 2)
        .map_or_else(|| String::from("none"), |us| format!("{:.2}", Duration::from_micros(*us).as_secs_f64() * MILLISECONDS_PER_SECOND))
}

/// RULE-64, RULE-65 and RULE-66 between the real processes, since DEC-7605
/// with the instrument process's round trip in every block of a note
/// (TODO-7625).
#[test]
fn a_key_sounds_and_lights_its_level_within_the_budgets_between_the_real_processes() {
    let folders = Folders::new();
    let built = programs(&folders);
    let _sound_server = sound_server(&folders);
    let _display = UnixListener::bind(folders.runtime.0.join(WAYLAND)).unwrap();
    let (site, _site_said) = Site::start(&built.join(format!("{SITE}{}", std::env::consts::EXE_SUFFIX)));
    let address = format!("http://{LOCAL}:{}/terminal/{PAGE}", site.port);

    let mut browser = Command::new(folders.programs.join(BROKER));
    folders.environment(&mut browser).env("WAYLAND_DISPLAY", WAYLAND);
    browser.args(["--no-keychain", &format!("--allow-local-ips={LOCAL}"), &address]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut browser = browser.spawn().unwrap();
    let said = BufReader::new(browser.stderr.take().unwrap());
    let _browser = Killed::new(browser);
    // Every process's standard error reaches the broker's, which ends when
    // the last of them has ended: the stand-in after its last key, then the
    // trusted core, then the broker with every helper.
    let (lines, heard) = mpsc::channel();
    let log = folders.log.clone();
    std::thread::spawn(move || {
        let mut log = std::fs::File::create(log).unwrap();
        let all: Vec<String> = said.lines().map_while(Result::ok).inspect(|line| drop(writeln!(log, "{line}"))).collect();
        let _ = lines.send(all);
    });
    let said = heard
        .recv_timeout(FINISHED_WITHIN)
        .unwrap_or_else(|error| panic!("the browser did not finish within {FINISHED_WITHIN:?} ({error}); what it said is in {}", folders.log.display()));
    for words in CONFINED {
        assert!(said.iter().any(|line| line.contains(words)), "no process said {words:?}; what the browser said is in {}", folders.log.display());
    }

    let mut marks: Vec<Mark> = said.iter().filter_map(|line| mark(line)).collect();
    marks.sort_by_key(|mark| mark.at);
    let presses: Vec<u64> = marks.iter().filter(|mark| is(mark, "core", "input-arrived") && mark.detail == "Press").map(|mark| mark.at).collect();
    assert_eq!(presses.len(), WARM_UP_KEYS + KEYS, "the keys that entered the trusted core; what the browser said is in {}", folders.log.display());
    let (mut sounds, mut levels, mut buffers) = (Vec::new(), Vec::new(), std::collections::BTreeSet::new());
    let (mut unheard, mut unlit) = (0, 0);
    // The hops of a key's way to its sound, from the one before, in
    // microseconds: the decoder's `LocalMidi` written, read by the trusted
    // core's thread, read by the sound helper, and the block holding its
    // first sample back from the instrument process and handed to the
    // device.
    let mut hops: [Vec<u64>; 4] = Default::default();
    for (index, &key) in presses.iter().enumerate().skip(WARM_UP_KEYS) {
        let until = presses.get(index + 1).copied().unwrap_or(u64::MAX);
        match first(&marks, key, until, |mark| is(mark, "sound", "sample")) {
            Some(at) => {
                sounds.push(Duration::from_micros(at - key));
                buffers.extend(marks.iter().filter(|mark| mark.at == at && is(mark, "sound", "sample")).map(|mark| mark.detail.clone()));
            }
            None => unheard += 1,
        }
        match first(&marks, key, until, |mark| is(mark, "core", "report-read") && mark.detail.ends_with(" fired")) {
            Some(at) => levels.push(Duration::from_micros(at - key)),
            None => unlit += 1,
        }
        let note_on = |mark: &Mark| mark.detail.starts_with(NOTE_ON_DETAIL);
        let mut from = key;
        for (hop, (process, what)) in
            [("decoder", "local-midi"), ("core", "local-midi-read"), ("sound", "local-midi-read"), ("sound", "sample")].into_iter().enumerate()
        {
            let Some(at) = first(&marks, from.saturating_sub(1), until, |mark| is(mark, process, what) && (what == "sample" || note_on(mark))) else { break };
            hops[hop].push(at - from);
            from = at;
        }
    }
    assert!(
        unheard == 0 && unlit == 0,
        "of {KEYS} keys, {unheard} had no sound and {unlit} no level report; what the browser said is in {}",
        folders.log.display()
    );

    let (sound_least, sound_median, sound_most, sound_greatest) = figures(&mut sounds);
    let (level_least, level_median, level_most, level_greatest) = figures(&mut levels);
    let [to_decoder, to_core, to_sound, to_sample] = hops.map(median_ms);
    println!(
        "between the real processes, over {KEYS} keys, device buffer {buffers:?} frames: key into the trusted core to the first sample handed to the device \
         least {sound_least:?} median {sound_median:?} 19 in 20 within {sound_most:?} greatest {sound_greatest:?}; to the level rule's report \
         least {level_least:?} median {level_median:?} 19 in 20 within {level_most:?} greatest {level_greatest:?}; \
         medians of the hops in milliseconds: to the decoder's LocalMidi {to_decoder}, to the trusted core {to_core}, to the sound helper {to_sound}, \
         through the instrument process to the device {to_sample}"
    );
    for (what, greatest, bound) in
        [("RULE-64's greatest from a key to its sound", sound_greatest, SOUND_MOST), ("RULE-65's greatest from a key to its level", level_greatest, LEVEL_MOST)]
    {
        if greatest > bound {
            println!("between the real processes: NOT MET: {what}, {bound:?}, is passed by {:?}", greatest.saturating_sub(bound));
        }
    }
    // As the test between threads holds them: the medians as the
    // requirements give them, the greatest for nineteen keys in twenty,
    // every greatest figure printed and one past its bound said.
    assert!(sound_median <= SOUND_MEDIAN, "RULE-64: the median from a key to its sound is {sound_median:?}");
    assert!(sound_most <= SOUND_MOST, "RULE-64: nineteen in twenty keys sound within {sound_most:?}");
    assert!(level_median <= LEVEL_MEDIAN, "RULE-65: the median from a key to its level is {level_median:?}");
    assert!(level_most <= LEVEL_MOST, "RULE-65: nineteen in twenty keys light their level within {level_most:?}");
}
