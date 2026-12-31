//! A private desktop session for the tests that run the browser's real
//! processes on Linux: a home of the test's own with every XDG folder in
//! it, a runtime folder of its own, and a private `PipeWire` whose only
//! output is a null sink, so that nothing reaches the person's own sound
//! server, sound card, display or profile (DEVELOPMENT.md section 15).
//! Shared by the timed test between the real processes
//! (`timed_processes.rs`) and the real browser over every page
//! (`every_page.rs`, REQ-8058 part 3).
//!
//! The sound server serves `PulseAudio`'s protocol too (`pipewire-pulse`),
//! as a desktop's does: the sound helper opens ALSA's `default`, which is
//! `PipeWire`'s plug-in where `pipewire-alsa` is installed and
//! `PulseAudio`'s where `libasound2-plugins` is instead, and that one finds
//! no server without `PulseAudio`'s socket (TODO-7625).

#![allow(dead_code, reason = "each test uses part of this")]

use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::reference_channel::Killed;

/// The private sound server's programs.
pub const SOUND_SERVER_TOOLS: [&str; 5] = ["pipewire", "pipewire-pulse", "wireplumber", "pw-cli", "wpctl"];
/// `PipeWire`'s socket in its runtime folder (`PW_DEFAULT_REMOTE`).
pub const PIPEWIRE_SOCKET: &str = "pipewire-0";
/// `PulseAudio`'s socket in its runtime folder, where `pipewire-pulse`
/// listens and the `PulseAudio` client looks (`pulse-client.conf(5)`).
pub const PULSE_SOCKET: &str = "pulse/native";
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
/// The longest path of a local socket (`sun_path` is 108 bytes with its
/// terminating zero, unix(7)).
pub const MOST_SOCKET_PATH: usize = 107;
/// A ceiling on each step of the private sound server's start, which takes
/// well under a second.
const SOUND_SERVER_WITHIN: Duration = Duration::from_secs(20);
/// How often the sound server is asked meanwhile.
pub const POLL: Duration = Duration::from_millis(50);
/// The runtime folder's mode: its owner's alone, as the XDG base directory
/// specification asks of `XDG_RUNTIME_DIR`.
const RUNTIME_MODE: u32 = 0o700;
/// Where the private session's programs are looked for.
pub const SEARCH_PATH: &str = "/usr/bin:/bin";

/// The private runtime folder, removed with the session.
struct Runtime(PathBuf);

impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A private session: its home and its runtime folder.
pub struct Session {
    /// A home of the test's own, with every XDG folder in it: the sound
    /// server's, and the browser's unless a run gives it another.
    pub home: PathBuf,
    runtime: Runtime,
}

impl Session {
    /// A session whose home is `home` and whose runtime folder is
    /// `runtime`, both made empty first. Each of `sockets`, a path in the
    /// runtime folder, must be short enough for a local socket.
    pub fn new(home: &Path, runtime: &Path, sockets: &[&str]) -> Self {
        let _ = std::fs::remove_dir_all(home);
        std::fs::create_dir_all(home).unwrap();
        let _ = std::fs::remove_dir_all(runtime);
        std::fs::DirBuilder::new().recursive(true).mode(RUNTIME_MODE).create(runtime).unwrap();
        for socket in [PIPEWIRE_SOCKET, PULSE_SOCKET].iter().chain(sockets) {
            let path = runtime.join(socket);
            assert!(path.as_os_str().len() <= MOST_SOCKET_PATH, "{} is too long for a socket", path.display());
        }
        Self { home: home.to_path_buf(), runtime: Runtime(runtime.to_path_buf()) }
    }

    /// The runtime folder.
    #[must_use]
    pub fn runtime(&self) -> &Path {
        &self.runtime.0
    }

    /// `command` with only the environment the test gives it: this home,
    /// its XDG folders and the private runtime folder.
    pub fn environment<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        self.environment_with_home(command, &self.home)
    }

    /// `command` with only the environment the test gives it, with `home`
    /// as its home and its XDG folders in it, and the private runtime
    /// folder.
    pub fn environment_with_home<'a>(&self, command: &'a mut Command, home: &Path) -> &'a mut Command {
        command
            .env_clear()
            .env("PATH", SEARCH_PATH)
            .env("HOME", home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_DATA_HOME", home.join(".local/share"))
            .env("XDG_STATE_HOME", home.join(".local/state"))
            .env("XDG_CACHE_HOME", home.join(".cache"))
            .env("XDG_RUNTIME_DIR", &self.runtime.0)
    }

    /// Asks `wpctl status` of the private server until `found` holds of
    /// its answer, within [`SOUND_SERVER_WITHIN`].
    fn until_status(&self, what: &str, found: impl Fn(&str) -> bool) {
        let deadline = Instant::now() + SOUND_SERVER_WITHIN;
        loop {
            let status = self.environment(&mut Command::new("wpctl")).arg("status").stderr(Stdio::null()).output().unwrap();
            if status.status.success() && found(&String::from_utf8_lossy(&status.stdout)) {
                return;
            }
            assert!(Instant::now() < deadline, "the private sound server: {what} within {SOUND_SERVER_WITHIN:?}");
            std::thread::sleep(POLL);
        }
    }

    /// Waits for `program`'s socket `name` in the private runtime folder,
    /// within `within`.
    pub fn until_socket(&self, program: &str, name: &str, within: Duration) {
        let socket = self.runtime.0.join(name);
        let deadline = Instant::now() + within;
        while !socket.exists() {
            assert!(Instant::now() < deadline, "the private {program} made no socket {name} within {within:?}");
            std::thread::sleep(POLL);
        }
    }

    /// The private `PipeWire`, with its `PulseAudio` server, `WirePlumber`
    /// to link the sound helper's stream, and a null sink as its one
    /// output, the default. The `PulseAudio` server's socket is there
    /// before the browser starts, as the sound helper's own root mounts
    /// back only the sockets it finds at its start (`confine`'s
    /// `runtime.rs`).
    pub fn sound_server(&self) -> [Killed; 3] {
        for tool in SOUND_SERVER_TOOLS {
            assert!(Command::new(tool).arg("--version").output().is_ok(), "the test needs PipeWire's {tool}, which is not installed");
        }
        let profile = self.home.join(".config/wireplumber/wireplumber.conf.d");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join("50-timed-test.conf"), WIREPLUMBER_PROFILE).unwrap();
        let start = |program: &str| {
            let child = self.environment(&mut Command::new(program)).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
            Killed::new(child)
        };
        let pipewire = start("pipewire");
        self.until_socket("PipeWire", PIPEWIRE_SOCKET, SOUND_SERVER_WITHIN);
        let pulse = start("pipewire-pulse");
        self.until_socket("pipewire-pulse", PULSE_SOCKET, SOUND_SERVER_WITHIN);
        let wireplumber = start("wireplumber");
        self.until_status("WirePlumber answers", |_| true);
        let made = self.environment(&mut Command::new("pw-cli")).args(["create-node", "adapter", NULL_SINK]).output().unwrap();
        assert!(made.status.success(), "the null sink was not made: {}", String::from_utf8_lossy(&made.stderr));
        // The default sink is marked `*` in the list.
        self.until_status("the null sink is the default output", |status| status.lines().any(|line| line.contains('*') && line.contains(NULL_SINK_NAME)));
        [pipewire, pulse, wireplumber]
    }
}
