//! `neoteletext-script-run`: the standalone runner (script-api.md section
//! 16). See the library, `script_run`.
//!
//! Two processes. This one reads the command line and every file, writes
//! every file, and runs no script. It starts itself again as the worker,
//! confined as the script host is (its pipes and nothing else), gives it the
//! files as bytes, and is given the run's files back. The worker runs the
//! scripts, the decoder's engine, the mixer and the PNG writer: everything
//! that reads untrusted bytes. With the live network the run cannot be
//! confined so, and says that it is not.
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "file access: the standalone runner, a developer's tool that reads a channel folder (DEC-7471 item 1)"
)]
// No panicking constructs: this crate reads input from outside the
// process. The same list is in each such crate; scripts/check.sh checks
// that they agree.
#![deny(
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects,
    clippy::unreachable,
    clippy::todo,
    clippy::unimplemented
)]

use std::io::{Seek as _, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use neoteletext_script::limits::SCRIPT_STACK_BYTES;
use script_run::args::{self, AudioKind, Command, NetworkMode, Options};
use script_run::blobs::{self, Blob, find};
use script_run::channel_files::{self, ChannelFiles, Piece, Piped, Rendered};
use script_run::expect::{self, EXPECT_FILE};
use script_run::files::Disk;
use script_run::files::Watched;
use script_run::flac::Flac;
use script_run::limits::{MAX_BLOB_BYTES, MAX_EXPECT_BYTES, WATCH_INTERVAL};
use script_run::limits::{SAMPLE_RATE_HZ, WAV_HEADER_BYTES};
use script_run::remote::Remote;
use script_run::run::{LOG_FILE, MESSAGE, RECORDING, REPORT_JSON, REPORT_TEXT, SOUND_FILE, STATUS, is_kept};
use script_run::sound::wav_header;
use script_run::worker::run_given;
use script_run::{Failure, Status, files};

/// The argument that makes this program the worker.
const WORKER: &str = "--worker";

/// The worker: confined first, before any thread exists and before a
/// byte of anything untrusted is read.
fn worker() -> ExitCode {
    match confine::apply(confine::Role::Script, None) {
        Ok(report) => eprintln!("neoteletext-script-run: the run is confined as the script host is: {report}"),
        Err(why) => {
            eprintln!(
                "neoteletext-script-run: the worker could not be confined, so nothing was run: {why}\n\
                 A script is run confined as the browser confines one. On Linux that needs a user namespace, which Ubuntu lets only\n\
                 programs with an AppArmor profile make (scripts/apparmor-development.sh covers the main checkout's build folder).\n\
                 To run a script you trust with no confinement, give --unconfined."
            );
            return ExitCode::from(Status::Usage.code());
        }
    }
    on_script_stack(serve_worker)
}

/// What the confined worker does, on the scripts' stack: reads the files
/// it is given, runs them and gives back what they made.
fn serve_worker() -> ExitCode {
    let given = match blobs::read(&mut std::io::stdin().lock()) {
        Ok(given) => given,
        Err(error) => {
            eprintln!("neoteletext-script-run: {error}");
            return ExitCode::from(Status::Usage.code());
        }
    };
    // From here the pipes carry the files the run asks for and what it
    // renders, then its files (script_run::channel_files).
    let mut piped = Piped::new(std::io::stdin().lock(), std::io::BufWriter::new(std::io::stdout().lock()));
    let made = run_given(&given, &mut piped);
    match piped.done(&made) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("neoteletext-script-run: {error}");
            ExitCode::from(Status::Usage.code())
        }
    }
}

/// Runs `work` on a thread of the scripts' stack, `SCRIPT_STACK_BYTES`, as
/// the script host runs its scripts: the main thread's stack is the
/// system's, 8 MiB on Linux and macOS but 1 MiB on Windows, where the
/// engine's load overflowed it and every run, confined or not, ended with
/// `STATUS_STACK_OVERFLOW` (13 December 2026). A panic on the thread is
/// the program's, as it was on the main thread.
fn on_script_stack(work: impl FnOnce() -> ExitCode + Send) -> ExitCode {
    std::thread::scope(|scope| match std::thread::Builder::new().name("scripts".into()).stack_size(SCRIPT_STACK_BYTES).spawn_scoped(scope, work) {
        Ok(thread) => thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
        Err(error) => {
            eprintln!("neoteletext-script-run: cannot start the scripts' thread: {error}");
            ExitCode::from(Status::Usage.code())
        }
    })
}

/// Starts the worker, gives it `given`, answers what it asks of `outside`
/// and takes what it made.
fn in_worker(given: &[Blob], outside: &mut Local) -> Result<Vec<Blob>, Failure> {
    let fail = |why: String| Failure::usage(format!("the worker process: {why}"));
    let program = std::env::current_exe().map_err(|error| fail(error.to_string()))?;
    let arguments = [std::ffi::OsString::from(WORKER)];
    let mut process = confine::spawn(&confine::Spawn {
        program: &program,
        arguments: &arguments,
        role: confine::Role::Script,
        // What the browser gives its script host: nothing on Linux and macOS;
        // on Windows the profile folders, without which no AppContainer can be
        // made and the worker is not started (decision 58).
        environment: &confine::environment(confine::Role::Script),
        writable: None,
        image: None,
    })
    .map_err(|error| fail(error.to_string()))?;
    let (Some(mut to), Some(mut from)) = (process.stdin.take(), process.stdout.take()) else { return Err(fail("it has no pipes".into())) };
    // Written whole before anything is read back: the worker reads
    // everything it is given before it writes anything.
    let sent = blobs::write(&mut to, given).map_err(|error| fail(error.to_string()));
    let made = match sent {
        Ok(()) => channel_files::serve(&mut from, &mut to, outside.disk.as_mut(), &mut outside.keep).map_err(fail),
        Err(failure) => Err(failure),
    };
    drop(to);
    let ended = process.wait().map_err(|error| fail(error.to_string()))?;
    // The watchdog of a run under --strict-time ends the worker with the
    // status of a stopped script, having written nothing.
    if made.is_err() && ended.code() == Some(i32::from(Status::Stopped.code())) {
        return Err(Failure {
            status: Status::Stopped,
            message: "the script was stopped: it passed a time limit and did not return (the watchdog ended the run)".into(),
        });
    }
    made.map_err(|failure| fail(format!("{} (it ended with {ended})", failure.message)))
}

/// Where `render`'s sound goes as it comes.
enum Audio {
    /// A WAV file, its header written last, when its length is known.
    Wav { file: std::fs::File, samples: usize },
    /// A FLAC stream, written whole at the end.
    Flac(Box<Flac>),
}

/// What keeps a render's sound and pictures, in this process.
#[derive(Default)]
struct Keep {
    audio: Option<(PathBuf, Audio)>,
    frames: Option<PathBuf>,
    /// The samples kept, and the loudest.
    samples: u64,
    peak: u16,
    pictures: u64,
}

impl Keep {
    /// What the options ask to keep: `--audio`, and `--frames`; for
    /// `--video`, a folder of pictures beside the video and a WAV file in
    /// it when no `--audio` was given.
    fn of(options: &Options) -> Result<Self, Failure> {
        let fail = |path: &Path, error: &dyn core::fmt::Display| Failure::usage(format!("{}: {error}", path.display()));
        let mut keep = Self { frames: frames_folder(options), ..Self::default() };
        if let Some(folder) = &keep.frames {
            std::fs::create_dir_all(folder).map_err(|error| fail(folder, &error))?;
        }
        if let Some(path) = audio_file(options) {
            if let Some(folder) = path.parent().filter(|folder| !folder.as_os_str().is_empty()) {
                std::fs::create_dir_all(folder).map_err(|error| fail(folder, &error))?;
            }
            let audio = if AudioKind::of(&path) == Some(AudioKind::Flac) {
                Audio::Flac(Box::new(Flac::new().map_err(Failure::usage)?))
            } else {
                let mut file = std::fs::File::create(&path).map_err(|error| fail(&path, &error))?;
                file.write_all(&wav_header(0)).map_err(|error| fail(&path, &error))?;
                Audio::Wav { file, samples: 0 }
            };
            keep.audio = Some((path, audio));
        }
        Ok(keep)
    }

    /// The sound file written whole.
    fn finish(&mut self) -> Result<(), Failure> {
        let Some((path, audio)) = self.audio.take() else { return Ok(()) };
        let fail = |error: &dyn core::fmt::Display| Failure::usage(format!("{}: {error}", path.display()));
        match audio {
            Audio::Wav { mut file, samples } => {
                file.seek(SeekFrom::Start(0)).map_err(|error| fail(&error))?;
                let header = wav_header(samples);
                debug_assert_eq!(header.len(), WAV_HEADER_BYTES);
                file.write_all(&header).and_then(|()| file.flush()).map_err(|error| fail(&error))
            }
            Audio::Flac(flac) => std::fs::write(&path, flac.finish().map_err(Failure::usage)?).map_err(|error| fail(&error)),
        }
    }
}

impl Rendered for Keep {
    fn sound(&mut self, samples: &[i16]) -> Result<(), String> {
        self.samples = self.samples.saturating_add(u64::try_from(samples.len()).unwrap_or(u64::MAX));
        self.peak = samples.iter().map(|sample| sample.unsigned_abs()).fold(self.peak, u16::max);
        match &mut self.audio {
            Some((_, Audio::Wav { file, samples: count })) => {
                *count = count.saturating_add(samples.len());
                let bytes: Vec<u8> = samples.iter().flat_map(|sample| sample.to_le_bytes()).collect();
                file.write_all(&bytes).map_err(|error| error.to_string())
            }
            Some((_, Audio::Flac(flac))) => flac.push(samples),
            None => Ok(()),
        }
    }

    fn frame(&mut self, number: u64, png: &[u8]) -> Result<(), String> {
        self.pictures = self.pictures.saturating_add(1);
        let Some(folder) = &self.frames else { return Ok(()) };
        std::fs::write(folder.join(picture_name(number)), png).map_err(|error| error.to_string())
    }
}

/// The name of a render's picture `number`.
fn picture_name(number: u64) -> String {
    format!("frame-{number:06}.png")
}

/// The pattern ffmpeg reads the pictures by.
const PICTURE_PATTERN: &str = "frame-%06d.png";

/// Where `render` writes its pictures: `--frames`, or for `--video`
/// alone a folder beside the video.
fn frames_folder(options: &Options) -> Option<PathBuf> {
    options.frames.clone().or_else(|| {
        options.video.as_ref().map(|video| {
            let mut name = video.file_stem().unwrap_or_default().to_os_string();
            name.push("-frames");
            video.with_file_name(name)
        })
    })
}

/// Where `render` writes its sound: `--audio`, or for `--video` alone a
/// WAV file in the pictures' folder.
fn audio_file(options: &Options) -> Option<PathBuf> {
    options.audio.clone().or_else(|| options.video.as_ref().and(frames_folder(options)).map(|folder| folder.join("sound.wav")))
}

/// The channel's files on this disk and where a render's output goes:
/// everything outside the run.
struct Local {
    disk: Box<dyn ChannelFiles>,
    keep: Keep,
}

impl ChannelFiles for Local {
    fn read(&mut self, name: &str, from: u64, most: usize) -> Option<Piece> {
        self.disk.read(name, from, most)
    }
}

impl Rendered for Local {
    fn sound(&mut self, samples: &[i16]) -> Result<(), String> {
        self.keep.sound(samples)
    }

    fn frame(&mut self, number: u64, png: &[u8]) -> Result<(), String> {
        self.keep.frame(number, png)
    }
}

/// Where ffmpeg is, if it is on the `PATH`: run as a program of its own,
/// never linked (DEC-7891).
fn ffmpeg() -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|folder| folder.join("ffmpeg")).find(|path| path.is_file()))
}

/// The video: the pictures and the sound joined by ffmpeg, or the command
/// that joins them printed when ffmpeg is not installed.
fn video(options: &Options) -> Result<(), Failure> {
    let (Some(video), Some(frames), Some(audio)) = (&options.video, frames_folder(options), audio_file(options)) else { return Ok(()) };
    // Teletext's pictures are small and sharp-edged: doubled, each dot
    // stays a square, and both sides are even, as H.264's 4:2:0 needs.
    let arguments: Vec<std::ffi::OsString> = vec![
        "-y".into(),
        "-loglevel".into(),
        "error".into(),
        "-framerate".into(),
        options.frame_rate.to_string().into(),
        "-i".into(),
        frames.join(PICTURE_PATTERN).into_os_string(),
        "-i".into(),
        audio.clone().into_os_string(),
        "-vf".into(),
        "scale=iw*2:ih*2:flags=neighbor".into(),
        "-c:v".into(),
        "libx264".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
        "-c:a".into(),
        "aac".into(),
        "-shortest".into(),
        video.clone().into_os_string(),
    ];
    let shown = arguments.iter().map(|argument| argument.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ");
    let Some(program) = ffmpeg() else {
        println!("ffmpeg is not installed, so no video was made. The pictures are in {} and the sound in {}; to join them:", frames.display(), audio.display());
        println!("  ffmpeg {shown}");
        return Ok(());
    };
    let ended = std::process::Command::new(program).args(&arguments).status().map_err(|error| Failure::usage(format!("ffmpeg: {error}")))?;
    if ended.success() {
        println!("video: {}", video.display());
        Ok(())
    } else {
        Err(Failure::usage(format!("ffmpeg could not make the video ({ended}); the command was: ffmpeg {shown}")))
    }
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), Failure> {
    if let Some(folder) = path.parent().filter(|folder| !folder.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder).map_err(|error| Failure::usage(format!("{}: {error}", folder.display())))?;
    }
    std::fs::write(path, bytes).map_err(|error| Failure::usage(format!("{}: {error}", path.display())))
}

/// Compares the run with the kept set, or writes the set.
fn kept(options: &Options, folder: &Path, made: &[Blob]) -> Result<Status, Failure> {
    let expect_file = folder.join(EXPECT_FILE);
    let old = if expect_file.is_file() { Some(expect::parse(&files::read(&expect_file, MAX_EXPECT_BYTES)?).map_err(Failure::usage)?) } else { None };
    if options.bless {
        let new = expect::blessed(old.as_ref(), made);
        for (name, bytes) in expect::kept_files(made) {
            write_file(&folder.join(name), bytes)?;
        }
        // A file the old set kept and this run did not make is no longer
        // part of the set. Only names `expect.json` itself listed are
        // removed, and the set is a committed one: its history is the way
        // back.
        for (name, _) in old.iter().flat_map(|old| &old.files) {
            if !new.files.iter().any(|(kept, _)| kept == name) {
                let _ = std::fs::remove_file(folder.join(name));
            }
        }
        write_file(&expect_file, &expect::write(&new))?;
        println!("kept {} files in {} (version {} of the set)", new.files.len(), folder.display(), new.version);
        return Ok(Status::Matched);
    }
    let Some(old) = old else {
        return Err(Failure::usage(format!("{}: no kept results there; run with --bless to write them", expect_file.display())));
    };
    let found = expect::differences(&old, made, &mut |name| files::read(&folder.join(name), MAX_BLOB_BYTES).ok());
    for difference in &found {
        eprintln!("neoteletext-script-run: differs: {difference}");
    }
    if found.is_empty() {
        println!("matched the {} kept files in {} (version {} of the set)", old.files.len(), folder.display(), old.version);
        Ok(Status::Matched)
    } else {
        Ok(Status::Differed)
    }
}

/// One run, from the command line to its exit status; gives the paths
/// it read, for `--watch`.
fn once(options: &Options, arguments: &[String]) -> (Result<Status, Failure>, Vec<Watched>) {
    let before = files::changed(&options.target);
    // A channel on the web is read through the browser's web client; a
    // channel's folder from this disk.
    let (disk, gathered): (Box<dyn ChannelFiles>, _) = match &options.remote {
        Some(channel_url) => match Remote::start(channel_url, options.local_channel()) {
            Ok(mut remote) => {
                let gathered = files::gather_remote(options, arguments, &mut remote).map(|given| (given, Vec::new()));
                (Box::new(remote), gathered)
            }
            Err(failure) => return (Err(failure), Vec::new()),
        },
        None => (Box::new(Disk::of(options)), files::gather(options, arguments)),
    };
    let (given, paths) = match gathered {
        Ok(gathered) => gathered,
        Err(failure) => return (Err(failure), vec![(options.target.clone(), before)]),
    };
    let result = (|| {
        let mut local = Local { disk, keep: Keep::of(options)? };
        let made = if options.network.is_live() || options.unconfined {
            eprintln!(
                "neoteletext-script-run: this run is NOT confined ({})",
                if options.unconfined { "--unconfined" } else { "the live network is asked for" }
            );
            run_given(&given, &mut local)
        } else {
            in_worker(&given, &mut local)?
        };
        local.keep.finish()?;
        if options.command == Command::Render {
            let seconds = local.keep.samples.checked_div(u64::from(SAMPLE_RATE_HZ)).unwrap_or(0);
            if let Some(path) = audio_file(options) {
                println!("sound: {} ({seconds} s, loudest sample {} of {})", path.display(), local.keep.peak, i16::MAX);
            }
            if let Some(folder) = frames_folder(options) {
                println!("pictures: {} in {}", local.keep.pictures, folder.display());
            }
        }
        // What the worker wrote is untrusted: only the names a run makes
        // are taken, each to the place the command line gave it.
        let status = find(&made, STATUS)
            .and_then(|bytes| bytes.first())
            .and_then(|digit| Status::of(digit.wrapping_sub(b'0')))
            .ok_or_else(|| Failure::usage("the worker gave no status"))?;
        let message = find(&made, MESSAGE).map(|bytes| String::from_utf8_lossy(bytes).into_owned());
        if let Some(log) = find(&made, LOG_FILE) {
            std::io::stdout().write_all(log).map_err(|error| Failure::usage(error.to_string()))?;
        }
        if let Some(report) = find(&made, REPORT_TEXT) {
            std::io::stdout().write_all(report).map_err(|error| Failure::usage(error.to_string()))?;
        }
        if matches!(status, Status::Refused | Status::Usage) {
            return Err(Failure { status, message: message.unwrap_or_default() });
        }
        if let Some(folder) = &options.out {
            for (name, bytes) in made.iter().filter(|(name, _)| is_kept(name)) {
                write_file(&folder.join(name), bytes)?;
            }
        }
        if let (Some(path), Some(bytes)) = (&options.wav, find(&made, SOUND_FILE)) {
            write_file(path, bytes)?;
        }
        if let (Some(path), Some(bytes)) = (&options.report, find(&made, REPORT_JSON)) {
            write_file(path, bytes)?;
        }
        if let (NetworkMode::Record(path), Some(bytes)) = (&options.network, find(&made, RECORDING)) {
            write_file(path, bytes)?;
        }
        if status == Status::Broken {
            return Err(Failure { status, message: message.unwrap_or_else(|| "a message between the browser's processes was refused".into()) });
        }
        if status == Status::Stopped {
            return Err(Failure { status, message: message.unwrap_or_else(|| "the script was stopped".into()) });
        }
        video(options)?;
        match &options.expect {
            Some(folder) => kept(options, folder, &made),
            None => Ok(status),
        }
    })();
    (result, paths)
}

fn report(result: &Result<Status, Failure>) -> Status {
    match result {
        Ok(status) => *status,
        Err(failure) => {
            eprintln!("neoteletext-script-run: {failure}");
            failure.status
        }
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.first().is_some_and(|first| first == WORKER) {
        return worker();
    }
    if args::wants_help(&arguments) {
        print!("{}", args::HELP);
        return ExitCode::SUCCESS;
    }
    let options = match args::parse(&arguments) {
        Ok(options) => options,
        Err(failure) => {
            eprintln!("neoteletext-script-run: {failure}");
            return ExitCode::from(failure.status.code());
        }
    };
    on_script_stack(|| run_and_watch(&options, &arguments))
}

/// Runs once, or, watching, again at each change of a file the run read.
fn run_and_watch(options: &Options, arguments: &[String]) -> ExitCode {
    loop {
        let (result, paths) = once(options, arguments);
        let status = report(&result);
        if !options.watch {
            return ExitCode::from(status.code());
        }
        println!("-- exit status {}; watching {} files for a change --", status.code(), paths.len());
        // The standard library has no notice of a file's change, and the
        // runner takes no library for one: the files' times are looked at
        // every WATCH_INTERVAL (the runner alone, for a person at a
        // keyboard; recorded as a departure from "wait on what you need").
        // Each file's time was taken as its reading began, so a change
        // made while the run was going starts the next at once.
        while paths.iter().all(|(path, seen)| files::changed(path) == *seen) {
            std::thread::sleep(WATCH_INTERVAL);
        }
    }
}
