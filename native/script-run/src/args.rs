//! The command line (script-api.md section 16): two commands.
//!
//! `render` is for a person who wants a page's sound, pictures or video
//! with no browser ([`HELP`]):
//!
//! ```text
//! neoteletext-script-run render FOLDER_OR_ADDRESS[/PAGE] [--keys "Enter, 2, 6"] [--input FILE]
//!     [--length 3m | --until-silent | --until-end] [--audio OUT.wav|OUT.flac]
//!     [--frames DIR] [--frame-rate N] [--video OUT.mp4] [--sounds DIR] ...
//! ```
//!
//! `run` is the test harness, for a page's developer and the browser's
//! tests:
//!
//! ```text
//! neoteletext-script-run run CHANNEL_OR_FILE [--page NNN[/SSSS]]
//!     [--ticks N] [--pace] [--seed TEXT] [--input FILE]
//!     [--network none|live|folder] [--network mock|replay|record FILE] [--serve DIR]
//!     [--out DIR] [--png-every N] [--png-at TICK,...] [--wav FILE]
//!     [--expect DIR] [--bless] [--report FILE] [--sounds DIR]
//!     [--channel-url URL] [--query TEXT] [--sound-allowed] [--strict-time] [--watch] [--unconfined]
//! ```
//!
//! `CHANNEL_OR_FILE` is a channel's folder, a page file (`.tti`, `.t42`)
//! or one script (`.js`).

use std::path::{Path, PathBuf};

use neoteletext_script::limits::TICKS_PER_SECOND;

use crate::Failure;
use crate::limits::{
    DEFAULT_CHANNEL_URL, DEFAULT_FRAME_RATE, DEFAULT_SEED, DEFAULT_TICKS, KEY_SPACING_TICKS, MAX_ARGUMENT_BYTES, MAX_ARGUMENTS, MAX_KEYS, MAX_RENDER_TICKS,
    MAX_SNAPSHOTS, MAX_TICKS,
};

/// What `render` is, for a person who is not a NeoTeletext developer:
/// printed by `neoteletext-script-run render --help`, `--help`, and
/// `render` alone.
pub const HELP: &str = "\
neoteletext-script-run render: play a NeoTeletext page with no browser, and keep its sound, its pictures or a video.

  neoteletext-script-run render WHERE [options]

WHERE is the page:
  a channel's folder on this computer         ~/channels/hackaday
  a page in it, by its three-digit number      ~/channels/hackaday/127
  a channel on the web, or one of its pages    https://example.com/hackaday/127
  a page file or a script                      ~/channels/demo/100.tti
With no page number, the channel's first page.

What happens on the page:
  --keys \"Enter, 2, 6\"   keys pressed in turn, each held a tenth of a second, half a second apart,
                         the first half a second in. Key names are the browser's: letters, digits,
                         Enter, Tab, Escape, Space, ArrowUp, ArrowDown, ArrowLeft, ArrowRight, and
                         the coloured keys ColorF0Red, ColorF1Green, ColorF2Yellow, ColorF3Blue.
  --input FILE           a timed script of keys, pointer moves and more, one event a line
                         (\"30 key Enter\" presses Enter after half a second; see script-api.md section 16).
  --query TEXT           the page's address query, such as language=ru.

When to stop (one of these; the default is --until-silent):
  --length TIME          after this long: 90s, 3m, 1h30m, or seconds alone.
  --until-silent         once the page has made sound and then fallen silent for three seconds,
                         with no stream playing. --length then gives the most it may take (four hours if not).
  --until-end            once the --keys or --input have all been given.

What to keep (at least one):
  --audio FILE           the sound: FILE.wav (16-bit PCM) or FILE.flac (lossless), mono, 48 kHz.
  --frames DIR           the screen, as numbered pictures DIR/frame-000000.png, ... at --frame-rate.
  --frame-rate N         pictures a second for --frames and --video: 1, 2, 3, 4, 5, 6, 10, 12, 15, 20, 30
                         or 60, each a whole number of the page's 60 steps a second (30 if not given).
  --video FILE           a video of the screen with its sound, made by ffmpeg if it is installed. Without
                         ffmpeg the pictures and the sound are kept, and the command that joins them printed.

Where the page's files come from:
  --sounds DIR           another folder to look in for the page's sound files and streams, for a channel
                         whose stream files are kept apart from its folder (they go together when served).
The page's requests for its own channel's files are answered from the channel's files. A channel on
the web is fetched as the browser fetches it, through the browser's own fetcher and its protections.
  --network live         let the page reach the rest of the web as well; its script then runs
                         unconfined, in this process, and in real time.

The page runs as fast as the computer allows, not in real time, and its sound is made as the browser
would make it, with nothing dropped for want of time. Scripts run confined, as the browser runs them;
--unconfined runs them in this process, for a system that refuses the sandbox.

Exit status: 0 done, 2 the page's script was stopped, 3 it was refused, 4 bad arguments or files.
";

/// Which of the two commands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Command {
    /// The test harness: a run compared with kept results.
    #[default]
    Run,
    /// A page rendered for a person: its sound, pictures or video.
    Render,
}

/// When a run stops, besides its length.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stop {
    /// After its length (`--ticks`, `--length`).
    #[default]
    Length,
    /// Once the page has made sound and then fallen silent, with no stream
    /// playing (`--until-silent`).
    Silent,
    /// Once the input has all been given (`--until-end`).
    InputEnd,
}

/// What the command line is, for a message that refuses one.
pub const USAGE: &str = "usage: neoteletext-script-run render WHERE [options] (neoteletext-script-run render --help)\n   \
or: neoteletext-script-run run CHANNEL_OR_FILE [--page NNN[/SSSS]] \
[--ticks N] [--pace] [--seed TEXT] [--input FILE] [--network none|live|folder | --network mock|replay|record FILE] [--serve DIR] \
[--out DIR] [--png-every N] [--png-at TICK,...] [--wav FILE] [--expect DIR] [--bless] [--report FILE] [--sounds DIR] \
[--channel-url URL] [--query TEXT] [--sound-allowed] [--strict-time] [--watch] [--unconfined]";

/// Where a run's network answers come from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum NetworkMode {
    /// Every request fails.
    #[default]
    None,
    /// A table of answers.
    Mock(PathBuf),
    /// A recording, each answer given once.
    Replay(PathBuf),
    /// The real web client, with what it answered written down.
    Record(PathBuf),
    /// The real web client.
    Live,
    /// The channel's own folder answers its scripts' fetches of its own
    /// files, and nothing else is reached (`network::Folder`).
    Folder,
}

impl NetworkMode {
    /// Whether the mode reaches the real network, and so cannot run
    /// confined as the script host is.
    #[must_use]
    pub const fn is_live(&self) -> bool {
        matches!(self, Self::Live | Self::Record(_))
    }
}

/// The audio file kinds `--audio` writes, by extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioKind {
    /// 16-bit PCM in a WAV file.
    Wav,
    /// FLAC, lossless.
    Flac,
}

impl AudioKind {
    /// The kind a file's name asks for.
    #[must_use]
    pub fn of(path: &Path) -> Option<Self> {
        match path.extension().and_then(|extension| extension.to_str()).map(str::to_ascii_lowercase).as_deref() {
            Some("wav") => Some(Self::Wav),
            Some("flac") => Some(Self::Flac),
            _ => None,
        }
    }
}

/// A run, as its command line asked for it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "the command line's switches, each one of its own")]
pub struct Options {
    /// Which command.
    pub command: Command,
    /// The channel's folder, a page file or a script; empty for a channel
    /// on the web.
    pub target: PathBuf,
    /// The address of a channel on the web the run shows, ending `/`.
    pub remote: Option<String>,
    /// Further folders a run's sound files and streams are looked for in.
    pub sounds: Vec<PathBuf>,
    /// The keys `--keys` presses, by their names.
    pub keys: Vec<String>,
    /// When the run stops, besides its length.
    pub stop: Stop,
    /// Where `render` writes the sound, a `.wav` or a `.flac` file.
    pub audio: Option<PathBuf>,
    /// Where `render` writes the pictures.
    pub frames: Option<PathBuf>,
    /// Pictures a second, for `--frames` and `--video`.
    pub frame_rate: u64,
    /// Where `render` writes a video.
    pub video: Option<PathBuf>,
    /// The page, as three hexadecimal digits, and its sub-code.
    pub page: Option<(u16, Option<u16>)>,
    /// The ticks to step.
    pub ticks: u64,
    /// Step on the wall clock, for watching.
    pub pace: bool,
    /// What the seed is made from.
    pub seed: String,
    /// The input script.
    pub input: Option<PathBuf>,
    /// The network.
    pub network: NetworkMode,
    /// The folder a local server answers from, for the live network.
    pub serve: Option<PathBuf>,
    /// Where the snapshots are written.
    pub out: Option<PathBuf>,
    /// A snapshot every this many ticks.
    pub png_every: Option<u64>,
    /// A snapshot after each of these ticks.
    pub png_at: Vec<u64>,
    /// Where the sound is written.
    pub wav: Option<PathBuf>,
    /// The kept results to compare with.
    pub expect: Option<PathBuf>,
    /// Write the kept results instead of comparing.
    pub bless: bool,
    /// Where the report is written as JSON.
    pub report: Option<PathBuf>,
    /// The address the scripts are told their channel has.
    pub channel_url: String,
    /// The query of the address the page is opened at, without its `?`,
    /// as `nt.page.query` gives it (script-api.md section 3.3); empty for
    /// none.
    pub query: String,
    /// Sound is allowed from the start, as if the viewer had pressed a key.
    pub sound_allowed: bool,
    /// Hold the scripts to the browser's time limits on the wall clock.
    pub strict_time: bool,
    /// Run again whenever a file read for the run changes.
    pub watch: bool,
    /// Run in this process with no confinement: for a script the person
    /// running it trusts, where the system refuses the sandbox.
    pub unconfined: bool,
    /// `--length` was given, so that `--until-silent` keeps it as its
    /// most.
    pub length_given: bool,
}

impl Options {
    /// Whether `tick` is one `--frames` and `--video` take a picture after:
    /// one in every `TICKS_PER_SECOND / frame_rate` ticks, from the first.
    #[must_use]
    pub fn is_frame_tick(&self, tick: u64) -> bool {
        (self.frames.is_some() || self.video.is_some()) && TICKS_PER_SECOND.checked_div(self.frame_rate).is_some_and(|every| tick.checked_rem(every) == Some(0))
    }

    /// Whether the channel is served from this computer: `--serve`, or a
    /// channel on the web at a loopback address. Its scripts and its
    /// files may then be fetched from this computer, as a developer's
    /// browser started to try a local channel allows (DEC-7466 item 2).
    #[must_use]
    pub fn local_channel(&self) -> bool {
        const LOOPBACK_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];
        let host = |url: &str| {
            let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
            let authority = rest.split('/').next().unwrap_or_default();
            // A port follows the last colon, outside an IPv6 address's brackets.
            match authority.rsplit_once(':') {
                Some((host, port)) if !port.contains(']') => host.to_owned(),
                _ => authority.to_owned(),
            }
        };
        self.serve.is_some() || self.remote.as_deref().is_some_and(|url| LOOPBACK_HOSTS.contains(&host(url).as_str()))
    }

    /// The ticks after whose step a snapshot is taken, rising, no tick
    /// twice: those `--png-every` and `--png-at` name, or the last tick
    /// alone when neither is given.
    #[must_use]
    pub fn snapshot_ticks(&self) -> Vec<u64> {
        let last = self.ticks.saturating_sub(1);
        let mut ticks: Vec<u64> = self.png_at.iter().copied().filter(|tick| *tick <= last).collect();
        if let Some(every) = self.png_every.filter(|every| *every > 0) {
            let mut tick = every.saturating_sub(1);
            while tick <= last {
                ticks.push(tick);
                tick = tick.saturating_add(every);
            }
        }
        if self.png_every.is_none() && self.png_at.is_empty() && self.command == Command::Run {
            ticks.push(last);
        }
        ticks.sort_unstable();
        ticks.dedup();
        ticks
    }
}

fn usage(why: &str) -> Failure {
    Failure::usage(format!("{why}\n{USAGE}"))
}

fn render_usage(why: &str) -> Failure {
    Failure::usage(format!("{why}\n(neoteletext-script-run render --help says how it is used)"))
}

/// A length as `--length` takes it: `90s`, `3m`, `1h30m`, or seconds
/// alone; in ticks, from one tick to [`MAX_RENDER_TICKS`].
fn length(text: &str) -> Option<u64> {
    const SECONDS_PER_MINUTE: u64 = 60;
    const SECONDS_PER_HOUR: u64 = 60 * SECONDS_PER_MINUTE;
    let mut seconds = 0_u64;
    let mut digits = String::new();
    for character in text.chars() {
        if character.is_ascii_digit() {
            digits.push(character);
            continue;
        }
        let unit = match character {
            'h' => SECONDS_PER_HOUR,
            'm' => SECONDS_PER_MINUTE,
            's' => 1,
            _ => return None,
        };
        seconds = seconds.checked_add(digits.parse::<u64>().ok()?.checked_mul(unit)?)?;
        digits.clear();
    }
    if !digits.is_empty() {
        seconds = seconds.checked_add(digits.parse::<u64>().ok()?)?;
    }
    seconds.checked_mul(TICKS_PER_SECOND).filter(|ticks| (1..=MAX_RENDER_TICKS).contains(ticks))
}

/// The keys of `--keys`: names with commas between, each a key's name
/// as the browser gives it to a script.
fn keys(text: &str) -> Option<Vec<String>> {
    let names: Vec<String> = text.split(',').map(|name| name.trim().to_owned()).collect();
    let plain =
        |name: &String| !name.is_empty() && name.len() <= neoteletext_script::limits::MAX_KEY_NAME_BYTES && name.bytes().all(|byte| byte.is_ascii_graphic());
    (names.len() <= MAX_KEYS && names.iter().all(plain)).then_some(names)
}

/// Where `render`'s page is: a channel on the web, a channel's folder, a
/// page of either by its number, or a page file or a script.
fn place(options: &mut Options, text: &str) -> Result<(), Failure> {
    let numbered = |tail: &str| page(tail).filter(|_| tail.len() == 3);
    if text.starts_with("https://") || text.starts_with("http://") {
        // A page's number is a part of the path, never the host: what is
        // before it holds the scheme's two slashes at least.
        const SCHEME_SLASHES: usize = 2;
        let (channel, page) = match text.trim_end_matches('/').rsplit_once('/') {
            Some((channel, tail)) if numbered(tail).is_some() && channel.matches('/').count() >= SCHEME_SLASHES => (format!("{channel}/"), numbered(tail)),
            _ => (if text.ends_with('/') { text.to_owned() } else { format!("{text}/") }, None),
        };
        if !channel.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(render_usage("a channel's address is visible ASCII, with no spaces"));
        }
        options.remote = Some(channel.clone());
        options.channel_url = channel;
        options.page = options.page.or(page);
        return Ok(());
    }
    // A last part of three hexadecimal digits is a page's number, not a
    // folder's name: a channel's page files are named by it (the engine's
    // REQ-508), and the folder is its channel's.
    let path = PathBuf::from(text.trim_end_matches('/'));
    let tail = path.file_name().and_then(|name| name.to_str()).and_then(numbered);
    match (tail, path.parent()) {
        (Some(page), Some(folder)) => {
            options.target = if folder.as_os_str().is_empty() { PathBuf::from(".") } else { folder.to_path_buf() };
            options.page = options.page.or(Some(page));
        }
        _ => options.target = path,
    }
    Ok(())
}

/// A page as `NNN` or `NNN/SSSS`, in hexadecimal.
fn page(text: &str) -> Option<(u16, Option<u16>)> {
    let (number, subcode) = text.split_once('/').map_or((text, None), |(number, subcode)| (number, Some(subcode)));
    let hexadecimal = |digits: &str, length: usize| {
        (digits.len() == length && digits.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| u16::from_str_radix(digits, 16).ok()).flatten()
    };
    let number = hexadecimal(number, 3).filter(|number| neoteletext_core::types::PageAddress::from_mpp(*number).is_some())?;
    match subcode {
        None => Some((number, None)),
        Some(subcode) => Some((number, Some(hexadecimal(subcode, 4)?))),
    }
}

/// Takes the option `flag` with its `value`, and for `--network` the
/// file after it from `rest`.
fn valued(options: &mut Options, flag: &str, value: &String, rest: &mut core::slice::Iter<'_, String>) -> Result<(), Failure> {
    let number = |most: u64| value.parse::<u64>().ok().filter(|number| (1..=most).contains(number));
    match flag {
        "--page" => options.page = Some(page(value).ok_or_else(|| usage("--page takes NNN or NNN/SSSS in hexadecimal, a page from 100 to 8FF"))?),
        "--ticks" => options.ticks = number(MAX_TICKS).ok_or_else(|| usage(&format!("--ticks takes a whole number from 1 to {MAX_TICKS}")))?,
        "--seed" => options.seed.clone_from(value),
        "--input" => options.input = Some(value.into()),
        "--network" => {
            options.network = match value.as_str() {
                "none" => NetworkMode::None,
                "live" => NetworkMode::Live,
                "folder" => NetworkMode::Folder,
                mode @ ("mock" | "replay" | "record") => {
                    let file: PathBuf = rest.next().ok_or_else(|| usage(&format!("--network {mode} takes a file")))?.into();
                    match mode {
                        "mock" => NetworkMode::Mock(file),
                        "replay" => NetworkMode::Replay(file),
                        _ => NetworkMode::Record(file),
                    }
                }
                _ => return Err(usage("--network takes none, live, folder, mock FILE, replay FILE or record FILE")),
            };
        }
        "--serve" => options.serve = Some(value.into()),
        "--out" => options.out = Some(value.into()),
        "--png-every" => options.png_every = Some(number(MAX_TICKS).ok_or_else(|| usage("--png-every takes a whole number of ticks, at least 1"))?),
        "--png-at" => {
            for tick in value.split(',') {
                options.png_at.push(
                    tick.parse::<u64>()
                        .ok()
                        .filter(|tick| *tick < MAX_TICKS)
                        .ok_or_else(|| usage("--png-at takes ticks, counted from 0, with commas between"))?,
                );
            }
        }
        "--wav" => options.wav = Some(value.into()),
        "--sounds" => options.sounds.push(value.into()),
        "--length" => {
            options.ticks = length(value).ok_or_else(|| render_usage("--length takes a time such as 90s, 3m or 1h30m, at most four hours"))?;
            options.length_given = true;
        }
        "--keys" => options.keys = keys(value).ok_or_else(|| render_usage("--keys takes key names with commas between, such as \"Enter, 2, 6\""))?,
        "--audio" => {
            let path = PathBuf::from(value);
            if AudioKind::of(&path).is_none() {
                return Err(render_usage("--audio writes a .wav or a .flac file: its name says which"));
            }
            options.audio = Some(path);
        }
        "--frames" => options.frames = Some(value.into()),
        "--frame-rate" => {
            options.frame_rate =
                value.parse::<u64>().ok().filter(|rate| *rate > 0 && TICKS_PER_SECOND.is_multiple_of(*rate)).ok_or_else(|| {
                    render_usage("--frame-rate takes 1, 2, 3, 4, 5, 6, 10, 12, 15, 20, 30 or 60: a whole number of the page's steps a picture")
                })?;
        }
        "--video" => options.video = Some(value.into()),
        "--expect" => options.expect = Some(value.into()),
        "--report" => options.report = Some(value.into()),
        "--channel-url" => {
            let plain = value.bytes().all(|byte| byte.is_ascii_graphic());
            if !plain || !(value.starts_with("https://") || value.starts_with("http://")) || !value.ends_with('/') {
                return Err(usage("--channel-url takes an http: or https: address that ends in `/`, a channel's folder"));
            }
            options.channel_url.clone_from(value);
        }
        "--query" => {
            // An address's query, as the browser carries one: visible ASCII.
            if value.is_empty() || value.starts_with('?') || !value.bytes().all(|byte| byte.is_ascii_graphic()) {
                return Err(usage("--query takes the query of the page's address without its `?`, such as language=ru"));
            }
            options.query.clone_from(value);
        }
        _ => return Err(usage(&format!("`{flag}` is not an option"))),
    }
    Ok(())
}

/// What `render` adds to the command line's checks, and its defaults:
/// the place of its page, its sound allowed from the start, the length a
/// stop condition is held to, and a channel's folder as its network.
fn render_checks(options: &mut Options, target: &str) -> Result<(), Failure> {
    place(options, target)?;
    if options.audio.is_none() && options.frames.is_none() && options.video.is_none() {
        return Err(render_usage("render keeps --audio, --frames or --video: name at least one"));
    }
    if !options.keys.is_empty() && options.input.is_some() {
        return Err(render_usage("--keys and --input both say what is pressed: give one"));
    }
    if options.stop == Stop::InputEnd && options.keys.is_empty() && options.input.is_none() {
        return Err(render_usage("--until-end stops when the --keys or --input have been given, and neither was"));
    }
    if options.expect.is_some() || options.watch || options.pace {
        return Err(render_usage("--expect, --watch and --pace are run's, the test harness's"));
    }
    if !options.length_given && options.stop == Stop::Length {
        options.stop = Stop::Silent;
    }
    if !options.length_given {
        options.ticks = MAX_RENDER_TICKS;
    }
    // The person asked for the page's sound: it is allowed from the start,
    // as if they had pressed a key (section 3.5.10).
    options.sound_allowed = true;
    // The page's requests for its channel's own files are answered from
    // the channel's files, wherever they are, so that its script runs
    // confined; the live network, which a confined script cannot reach,
    // is asked for by name.
    if options.network == NetworkMode::None {
        options.network = NetworkMode::Folder;
    }
    let pressed = u64::try_from(options.keys.len()).unwrap_or(u64::MAX).saturating_add(1).saturating_mul(KEY_SPACING_TICKS);
    if pressed >= MAX_TICKS {
        return Err(render_usage("--keys: too many keys to press in ten minutes"));
    }
    Ok(())
}

/// Whether `arguments` ask for `render`'s help.
#[must_use]
pub fn wants_help(arguments: &[String]) -> bool {
    match arguments {
        [] => false,
        [only] => matches!(only.as_str(), "--help" | "-h" | "help" | "render"),
        [command, ask, ..] => command == "render" && matches!(ask.as_str(), "--help" | "-h"),
    }
}

/// Reads the arguments after the program's name.
///
/// # Errors
/// A [`Failure`] of status 4 saying what was wrong, with the usage.
pub fn parse(arguments: &[String]) -> Result<Options, Failure> {
    if arguments.len() > MAX_ARGUMENTS || arguments.iter().any(|argument| argument.len() > MAX_ARGUMENT_BYTES || argument.contains('\0')) {
        return Err(usage("too many arguments, or one too long"));
    }
    let [command, target, rest @ ..] = arguments else { return Err(usage("no command or nothing to run")) };
    let command = match command.as_str() {
        "run" => Command::Run,
        "render" => Command::Render,
        _ => return Err(usage(&format!("`{command}` is not a command: run or render"))),
    };
    let mut options = Options {
        command,
        target: target.into(),
        remote: None,
        sounds: Vec::new(),
        keys: Vec::new(),
        stop: Stop::Length,
        audio: None,
        frames: None,
        frame_rate: DEFAULT_FRAME_RATE,
        video: None,
        length_given: false,
        page: None,
        ticks: DEFAULT_TICKS,
        pace: false,
        seed: DEFAULT_SEED.to_owned(),
        input: None,
        network: NetworkMode::None,
        serve: None,
        out: None,
        png_every: None,
        png_at: Vec::new(),
        wav: None,
        expect: None,
        bless: false,
        report: None,
        channel_url: DEFAULT_CHANNEL_URL.to_owned(),
        query: String::new(),
        sound_allowed: false,
        strict_time: false,
        watch: false,
        unconfined: false,
    };
    let mut rest = rest.iter();
    while let Some(flag) = rest.next() {
        match flag.as_str() {
            "--pace" => options.pace = true,
            "--bless" => options.bless = true,
            "--watch" => options.watch = true,
            "--sound-allowed" => options.sound_allowed = true,
            "--strict-time" => options.strict_time = true,
            "--unconfined" => options.unconfined = true,
            "--until-silent" if command == Command::Render => options.stop = Stop::Silent,
            "--until-end" if command == Command::Render => options.stop = Stop::InputEnd,
            _ => {
                let value = rest.next().ok_or_else(|| usage(&format!("`{flag}` needs a value, or is not an option")))?;
                valued(&mut options, flag, value, &mut rest)?;
            }
        }
    }
    if command == Command::Render {
        render_checks(&mut options, target)?;
    } else if !options.keys.is_empty() || options.audio.is_some() || options.frames.is_some() || options.video.is_some() || options.length_given {
        return Err(usage("--keys, --length, --audio, --frames and --video are render's; run takes --input, --ticks and --wav"));
    }
    if options.bless && options.expect.is_none() {
        return Err(usage("--bless writes the kept results --expect names, and needs it"));
    }
    if options.serve.is_some() && !options.network.is_live() {
        return Err(usage("--serve starts a local server for --network live or --network record"));
    }
    if options.snapshot_ticks().len() > MAX_SNAPSHOTS {
        return Err(usage(&format!("MAX_SNAPSHOTS: the run would take more than {MAX_SNAPSHOTS} snapshots")));
    }
    if options.pace && options.expect.is_some() {
        return Err(usage("--pace is for watching, and a paced run is not compared with kept results"));
    }
    Ok(options)
}
