//! The broker's side: it starts the trusted core confined, then serves
//! its requests until it ends.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::connect::{Grant, serve_connector};
use super::local_files::{ChooseKind, Declaration, acknowledgement, decode_declaration};
use super::wire::{Exit, Reply, Request, decode_request, encode_reply};
use super::{Channel, MAX_DECLARATION, MAX_HELPERS, MAX_REPLY, MAX_REQUEST, MAX_UPDATE_STATE, Program, SEALING_KEY_BYTES, UpdaterGrant};
#[cfg(unix)]
use crate::unix as platform;
#[cfg(windows)]
use crate::windows as platform;
use crate::{Process, Report, Role, SharedImage, Spawn};

/// Reads the script of a name from the folder of a page file that was
/// given: the file's path, the script's name, and its bytes or why not.
pub type ReadScript<'a> = dyn Fn(&Path, &str) -> Result<Vec<u8>, String> + 'a;

/// The reply to a request for a file's script.
fn script_reply(read: Result<Vec<u8>, String>) -> Reply {
    match read {
        Ok(bytes) if bytes.len() <= MAX_REPLY => Reply::Source(bytes),
        Ok(_) => Reply::Failed(String::from("the script is too large")),
        Err(reason) => Reply::Failed(reason),
    }
}

/// What the broker does for the core that is not starting helpers.
pub struct Handlers<'a> {
    /// Reads a file channel, by its rules and bounds.
    pub read_source: &'a dyn Fn(&Path) -> Result<Vec<u8>, String>,
    /// Reads the script of this name from the folder of a page file that
    /// was given, and from nowhere else.
    pub read_script: &'a ReadScript<'a>,
    /// Hands a web address to the system's browser.
    pub open_web: &'a dyn Fn(&str) -> Result<(), String>,
    /// The environment a helper of a role is given.
    pub environment: &'a dyn Fn(Role) -> Vec<(OsString, OsString)>,
    /// The viewer key file's sealing key, read from the platform's secret store or
    /// made there.
    pub viewer_keys_key: &'a dyn Fn() -> Result<Vec<u8>, String>,
    /// Tells the launcher the version is healthy.
    pub healthy: &'a dyn Fn() -> Result<(), String>,
    /// The launcher's state file's bytes.
    pub update_state: &'a dyn Fn() -> Result<Vec<u8>, String>,
    /// What the updater, started with these arguments, may write and
    /// reach; refused where no launcher installed the browser.
    pub updater: &'a dyn Fn(&[String]) -> Result<UpdaterGrant, String>,
    /// Starts the chooser for the core (DEC-1551 item 1), and answers at
    /// once.
    pub choose: &'a dyn Fn(ChooseKind, &str, bool) -> Result<(), String>,
    /// The reading end of the pipe of what opens from outside, once.
    pub openings: &'a dyn Fn() -> Option<File>,
    /// Reads a picture the user chose in the picture dialog, by its rules
    /// and bounds (`docs/picture-tools.md`).
    pub read_picture: &'a dyn Fn(&Path) -> Result<Vec<u8>, String>,
    /// Reads a font for pictures the user chose in the font dialog, by its
    /// rules and its language's bound (renderer parity PAR-35).
    pub read_font: &'a dyn Fn(&Path) -> Result<Vec<u8>, String>,
    /// Writes a converted page where the user last chose to save one of
    /// this kind, once.
    pub save: &'a SaveHandler,
    /// Takes what the interface declares on its own channel, on a thread
    /// of that channel's.
    pub declared: Arc<dyn Fn(Declaration) + Send + Sync>,
    /// What a helper the broker connects for may reach, from the program,
    /// the arguments the core started it with and its UDP port (DEC-7502
    /// item 3): asked before it starts, and a helper refused one is not
    /// started.
    pub connections: &'a Granting<'a>,
    /// The sealed image every script host is given (TODO-7704): the
    /// snapshot after the prelude, made the first time it is asked for and
    /// kept; none where none can be made, and script hosts then copy it.
    pub script_image: &'a (dyn Fn() -> Option<&'a SharedImage> + 'a),
    /// Asks RealtimeKit to raise a thread of the sound path, when the
    /// kernel refuses the broker (DEC-8106).
    pub realtime_kit: &'a RealtimeKit,
}

/// What asks the desktop's RealtimeKit (`org.freedesktop.RealtimeKit1`,
/// `MakeThreadRealtimeWithPID`) to give a thread real-time precedence: the
/// process's and the thread's numbers in the broker's process namespace,
/// and the priority (DEC-8106). Asked on Linux alone.
pub type RealtimeKit = dyn Fn(u32, u32, u32) -> Result<(), String>;

/// What gives a helper its connector's grant.
pub type Granting<'a> = dyn Fn(Program, &[String], Option<u16>) -> Result<Grant, String> + 'a;

/// What writes a converted page where the user chose to save it.
pub type SaveHandler = dyn Fn(ChooseKind, &[u8]) -> Result<(), String>;

/// The core, started confined, and the broker's end of its channel.
pub struct Core {
    process: Process,
    channel: Channel,
    /// How it was confined.
    pub report: Report,
}

/// Starts the trusted core: `program` with `arguments`, confined, its
/// settings folder `writable` the one place it may write, with the
/// environment `environment`.
///
/// # Errors
/// When it cannot be started confined.
pub fn start_core(program: &Path, arguments: &[OsString], writable: &Path, environment: &[(OsString, OsString)]) -> io::Result<Core> {
    let (process, channel) = platform::start_core(&Spawn { program, arguments, role: Role::Core, environment, writable: Some(writable), image: None })?;
    let report = process.report.clone();
    Ok(Core { process, channel, report })
}

/// The helpers the broker started, by number.
struct Helpers {
    alive: BTreeMap<u32, Process>,
    next: u32,
    /// Each sound helper's own channel, by its number, on which it is
    /// handed the pipes of the instrument processes the core asks for
    /// (DEC-7605, DEC-7773 item 2); the core never holds it.
    sound_channels: BTreeMap<u32, Channel>,
    /// The instrument processes started for each sound helper, by the
    /// sound helper's number: ended and waited for with it, as they
    /// cannot serve another.
    partners: BTreeMap<u32, BTreeSet<u32>>,
    /// The thread given real-time precedence for each sound helper, by its
    /// number: one at a time, the one before made ordinary when the next
    /// is raised (DEC-8106).
    #[cfg(target_os = "linux")]
    raised: BTreeMap<u32, super::realtime::RaisedThread>,
}

impl Helpers {
    /// The next helper's number, never 0.
    fn number(&mut self) -> u32 {
        let id = self.next;
        self.next = self.next.wrapping_add(1).max(1);
        id
    }

    /// Helper `id` is gone or going: if it is a sound helper, its channel
    /// closes and each of its instrument processes is ended and waited
    /// for; if it is an instrument process, its sound helper no longer
    /// counts it.
    fn end_partners(&mut self, id: u32) {
        self.sound_channels.remove(&id);
        #[cfg(target_os = "linux")]
        self.raised.remove(&id);
        for partner in self.partners.remove(&id).unwrap_or_default() {
            if let Some(mut process) = self.alive.remove(&partner) {
                let _ = process.kill();
                let _ = process.wait();
            }
        }
        for partners in self.partners.values_mut() {
            partners.remove(&id);
        }
    }
}

/// The sound helper's instrument program (DEC-7605), beside the broker's
/// own: no [`Program`] names it, so the core can start one only as a sound
/// helper's, by [`Request::Instruments`], and never holds its pipes.
pub const INSTRUMENTS_PROGRAM: &str = "neoteletext-instruments";

/// Serves the core until it ends or breaks the channel; then ends every
/// helper still alive, and returns how the core ended.
///
/// # Errors
/// When the core cannot be waited for.
pub fn serve(mut core: Core, programs: &Path, handlers: &Handlers<'_>) -> io::Result<Exit> {
    let mut helpers = Helpers {
        alive: BTreeMap::new(),
        next: 1,
        sound_channels: BTreeMap::new(),
        partners: BTreeMap::new(),
        #[cfg(target_os = "linux")]
        raised: BTreeMap::new(),
    };
    while let Ok((kind, payload)) = core.channel.read_frame(MAX_REQUEST) {
        let request = match decode_request(kind, &payload) {
            Ok(request) => request,
            Err(error) => {
                eprintln!("neoteletext: the trusted core broke the broker's protocol and is ended: {error}");
                break;
            }
        };
        if answer(&mut core, &mut helpers, programs, handlers, request).is_err() {
            break;
        }
    }
    for (_, mut helper) in std::mem::take(&mut helpers.alive) {
        let _ = helper.kill();
        let _ = helper.wait();
    }
    drop(core.channel);
    core.process.wait().map(Exit::from)
}

/// Carries out one request and writes its reply.
fn answer(core: &mut Core, helpers: &mut Helpers, programs: &Path, handlers: &Handlers<'_>, request: Request) -> io::Result<()> {
    let reply = match request {
        // The spawn request's local network flag decides no sandbox since
        // DEC-7502: the broker's own list decides every helper's reach.
        Request::Spawn { program, local_network: _, udp_port, arguments } => {
            return answer_spawn(core, helpers, programs, handlers, program, udp_port, &arguments);
        }
        Request::Instruments(sound) => return answer_instruments(core, helpers, programs, handlers, sound),
        Request::RaiseThread { helper, thread } => raise_thread(helpers, handlers, helper, thread),
        Request::Kill(id) => {
            if let Some(helper) = helpers.alive.get_mut(&id) {
                let _ = helper.kill();
            }
            helpers.end_partners(id);
            Reply::Done
        }
        Request::ProcessorTime(id) => match helpers.alive.get(&id).map(Process::processor_time_us) {
            Some(Ok(microseconds)) => Reply::Spent(microseconds),
            Some(Err(error)) => Reply::Failed(error.to_string()),
            None => Reply::Failed(String::from("no such helper")),
        },
        Request::Wait(id) => {
            let waited = helpers.alive.remove(&id).map(|mut helper| helper.wait().map(|status| Exit::of(status, helper.memory_stop())));
            // A sound helper's instrument processes go with it (DEC-7605).
            helpers.end_partners(id);
            match waited {
                Some(Ok(exit)) => Reply::Exited(exit),
                Some(Err(error)) => Reply::Failed(error.to_string()),
                None => Reply::Failed(String::from("no such helper")),
            }
        }
        Request::Read(path) => match (handlers.read_source)(Path::new(&path)) {
            Ok(bytes) if bytes.len() <= MAX_REPLY => Reply::Source(bytes),
            Ok(_) => Reply::Failed(String::from("the channel is too large")),
            Err(reason) => Reply::Failed(reason),
        },
        Request::OpenWeb(address) => match (handlers.open_web)(&address) {
            Ok(()) => Reply::Done,
            Err(reason) => Reply::Failed(reason),
        },
        Request::LocalTime => match crate::local_time() {
            Ok(time) => Reply::Time(time),
            Err(error) => Reply::Failed(format!("the local time cannot be read: {error}")),
        },
        Request::ViewerKeysKey => match (handlers.viewer_keys_key)() {
            Ok(key) if key.len() == SEALING_KEY_BYTES => Reply::Key(key),
            Ok(_) => Reply::Failed(String::from("the secret store holds a key of the wrong length")),
            Err(reason) => Reply::Failed(reason),
        },
        Request::Healthy => match (handlers.healthy)() {
            Ok(()) => Reply::Done,
            Err(reason) => Reply::Failed(reason),
        },
        Request::UpdateState => match (handlers.update_state)() {
            Ok(bytes) if bytes.len() <= MAX_UPDATE_STATE => Reply::Source(bytes),
            Ok(_) => Reply::Failed(String::from("the launcher's state is too long")),
            Err(reason) => Reply::Failed(reason),
        },
        Request::ReadPicture(path) => match (handlers.read_picture)(Path::new(&path)) {
            Ok(bytes) if bytes.len() <= MAX_REPLY => Reply::Source(bytes),
            Ok(_) => Reply::Failed(String::from("the picture is too large")),
            Err(reason) => Reply::Failed(reason),
        },
        Request::ReadScript { file, name } => script_reply((handlers.read_script)(Path::new(&file), &name)),
        Request::ReadFont(path) => match (handlers.read_font)(Path::new(&path)) {
            Ok(bytes) if bytes.len() <= MAX_REPLY => Reply::Source(bytes),
            Ok(_) => Reply::Failed(String::from("the font is too large")),
            Err(reason) => Reply::Failed(reason),
        },
        Request::Save { kind, bytes } => match (handlers.save)(kind, &bytes) {
            Ok(()) => Reply::Done,
            Err(reason) => Reply::Failed(reason),
        },
        Request::Choose { kind, parent, keep } => match (handlers.choose)(kind, &parent, keep) {
            Ok(()) => Reply::Done,
            Err(reason) => Reply::Failed(reason),
        },
        Request::Openings => match (handlers.openings)() {
            Some(pipe) => {
                let bytes = encode_reply(&Reply::Pipe)?;
                return core.channel.send_file(&bytes, &pipe, &core.process);
            }
            None => Reply::Failed(String::from("the pipe was given already")),
        },
        Request::LookUpProxy { host, port } => super::connect::proxy_address(&host, port).map_or_else(Reply::Failed, Reply::ProxyAt),
    };
    core.channel.write(&encode_reply(&reply)?)
}

/// Starts the helper the core asked for and writes the reply: its pipes,
/// or why it did not start. A sound helper's own channel is kept, for the
/// pipes of the instrument processes the core asks for later (DEC-7605,
/// DEC-7773 item 2).
fn answer_spawn(
    core: &mut Core,
    helpers: &mut Helpers,
    programs: &Path,
    handlers: &Handlers<'_>,
    program: Program,
    udp_port: Option<u16>,
    arguments: &[String],
) -> io::Result<()> {
    if helpers.alive.len() >= MAX_HELPERS {
        return core.channel.write(&encode_reply(&Reply::Failed(String::from("too many helpers")))?);
    }
    let mut process = match start_helper(programs, program, udp_port, arguments, handlers) {
        Ok(process) => process,
        Err(error) => return core.channel.write(&encode_reply(&Reply::Failed(format!("cannot start the {}: {error}", program.name())))?),
    };
    let id = helpers.number();
    let report = process.report.to_string();
    let (Some(stdin), Some(stdout)) = (process.stdin.take(), process.stdout.take()) else {
        return core.channel.write(&encode_reply(&Reply::Failed(String::from("a helper without its pipes")))?);
    };
    // The sound helper's channel carries its instrument processes' pipes
    // (DEC-7605), and nothing else; the interface's, its declarations.
    if let Some(channel) = process.broker_side.take() {
        if program == Program::Sound {
            helpers.sound_channels.insert(id, channel);
            helpers.partners.insert(id, BTreeSet::new());
        } else {
            hear_declarations(channel, Arc::clone(&handlers.declared));
        }
    }
    helpers.alive.insert(id, process);
    send_spawned(core, id, &report, &stdin, &stdout)
}

/// Starts an instrument process for the sound helper `sound` (DEC-7605,
/// DEC-7773 item 2), hands its pipes to that sound helper alone, and tells
/// the core its number, or why it did not start. The core asks for one
/// for each channel identity whose views play local sounds; each counts
/// against [`MAX_HELPERS`] as any helper does.
fn answer_instruments(core: &mut Core, helpers: &mut Helpers, programs: &Path, handlers: &Handlers<'_>, sound: u32) -> io::Result<()> {
    let refuse = |core: &mut Core, reason: String| core.channel.write(&encode_reply(&Reply::Failed(reason))?);
    if helpers.alive.len() >= MAX_HELPERS {
        return refuse(core, String::from("too many helpers"));
    }
    let id = helpers.number();
    let (Some(channel), Some(sound_process)) = (helpers.sound_channels.get_mut(&sound), helpers.alive.get(&sound)) else {
        return refuse(core, String::from("no such sound helper"));
    };
    let path = programs.join(format!("{INSTRUMENTS_PROGRAM}{}", std::env::consts::EXE_SUFFIX));
    match start_instruments(&path, &(handlers.environment)(Role::Instruments), channel, sound_process, id) {
        Ok(process) => {
            // Its one thread renders, and is given real-time precedence
            // before it reads its first request (DEC-8106); refused, it
            // still runs, and the refusal was said.
            #[cfg(target_os = "linux")]
            if let Err(reason) = super::realtime::raise_instruments(process.id(), handlers.realtime_kit) {
                eprintln!("neoteletext: the instrument process's render thread was not raised: {reason}");
            }
            let report = process.report.to_string();
            helpers.alive.insert(id, process);
            helpers.partners.entry(sound).or_default().insert(id);
            core.channel.write(&encode_reply(&Reply::Linked { id, report })?)
        }
        Err(error) => refuse(core, format!("cannot start an instrument process: {error}")),
    }
}

/// Gives real-time precedence to the thread `thread` of the sound helper
/// numbered `helper`, as the sound helper numbers it in its own process
/// namespace (DEC-8106): only a thread of that very helper, and only one
/// of its threads at a time.
fn raise_thread(helpers: &mut Helpers, handlers: &Handlers<'_>, helper: u32, thread: u32) -> Reply {
    if !helpers.sound_channels.contains_key(&helper) {
        return Reply::Failed(String::from("no such sound helper"));
    }
    let Some(process) = helpers.alive.get(&helper) else {
        return Reply::Failed(String::from("no such sound helper"));
    };
    #[cfg(target_os = "linux")]
    {
        let before = helpers.raised.get(&helper).copied();
        match super::realtime::raise_sound_output(process.id(), thread, before, handlers.realtime_kit) {
            Ok(raised) => {
                helpers.raised.insert(helper, raised);
                Reply::Done
            }
            Err(reason) => Reply::Failed(reason),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (process, handlers, thread);
        Reply::Failed(String::from("the broker raises a helper's thread on Linux alone; elsewhere the output's thread raises itself"))
    }
}

/// Hears the interface's channel on a thread of its own (DEC-1551 item 3):
/// each declaration is taken, then acknowledged, and the interface sends the
/// core its intent only after that, so no read overtakes what allows it. A
/// message that breaks the protocol ends the channel, and the interface is
/// then believed about nothing more.
pub(crate) fn hear_declarations(mut channel: Channel, declared: Arc<dyn Fn(Declaration) + Send + Sync>) {
    std::thread::spawn(move || {
        while let Ok((kind, payload)) = channel.read_frame(MAX_DECLARATION) {
            match decode_declaration(kind, &payload) {
                Ok(declaration) => declared(declaration),
                Err(error) => {
                    eprintln!("neoteletext: the interface broke its channel to the broker, which is closed: {error}");
                    break;
                }
            }
            if channel.write(&acknowledgement()).is_err() {
                break;
            }
        }
    });
}

/// Starts one of the browser's own helpers, beside the broker.
fn start_helper(programs: &Path, program: Program, udp_port: Option<u16>, arguments: &[String], handlers: &Handlers<'_>) -> io::Result<Process> {
    // A UDP port is a fetcher's alone (REQ-6981): the request's reader
    // refused any other, and so does the broker's own start.
    if !super::wire::udp_allowed(program, udp_port) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "a UDP port is a fetcher's alone"));
    }
    let path: PathBuf = programs.join(program.file_name());
    // The updater's folder is the broker's rules', from where it is
    // installed, never the core's word.
    let grant = if program == Program::Updater { Some((handlers.updater)(arguments).map_err(io::Error::other)?) } else { None };
    let role = program.role();
    let writable = grant.as_ref().map(|grant| grant.staging.as_path());
    // What it may reach is decided before it starts (DEC-7502 item 3).
    let connections =
        if role.is_connected_by_the_broker() { Some((handlers.connections)(program, arguments, udp_port).map_err(io::Error::other)?) } else { None };
    // A script host is given the shared snapshot after the prelude, where
    // the broker could make one (TODO-7704).
    let image = if role == Role::Script { (handlers.script_image)() } else { None };
    let mut process = start_confined(&path, role, arguments, &(handlers.environment)(role), writable, image)?;
    if let Some(connections) = connections {
        serve_connector(&mut process, program.name(), connections)?;
    }
    Ok(process)
}

/// Starts an instrument process (DEC-7605), confined as
/// [`Role::Instruments`], and hands its two pipes, under the number `id`,
/// to the sound helper `sound` over the sound helper's own channel: the
/// trusted core never sees them, so the instrument process's only peer is
/// that sound helper, and it ends when the sound helper lets its pipes go.
///
/// # Errors
/// When it cannot be started confined, or its pipes cannot be handed over;
/// it is ended then.
fn start_instruments(path: &Path, environment: &[(OsString, OsString)], channel: &mut Channel, sound: &Process, id: u32) -> io::Result<Process> {
    // An instrument process runs no script, so it is given no snapshot image.
    let mut instruments = start_confined(path, Role::Instruments, &[], environment, None, None)?;
    let (Some(stdin), Some(stdout)) = (instruments.stdin.take(), instruments.stdout.take()) else {
        let _ = instruments.kill();
        let _ = instruments.wait();
        return Err(io::Error::other("the instrument process has no pipes"));
    };
    let handed =
        encode_reply(&Reply::Spawned { id, report: instruments.report.to_string() }).and_then(|bytes| channel.send_spawned(&bytes, &stdin, &stdout, sound));
    // The broker's copies of the pipes close here: the sound helper holds
    // the only ends.
    drop((stdin, stdout));
    if let Err(error) = handed {
        let _ = instruments.kill();
        let _ = instruments.wait();
        return Err(error);
    }
    Ok(instruments)
}

/// Starts the program at `path` confined as `role`, with `arguments` as the
/// core named them, and `image` if it is given one: the broker's start of every helper, and the stand-in's
/// of a real decoder or fetcher (`stand_in`), so the two cannot differ.
pub(crate) fn start_confined(
    path: &Path,
    role: Role,
    arguments: &[String],
    environment: &[(OsString, OsString)],
    writable: Option<&Path>,
    image: Option<&SharedImage>,
) -> io::Result<Process> {
    let arguments: Vec<OsString> = arguments.iter().map(OsString::from).collect();
    crate::spawn(&Spawn { program: path, arguments: &arguments, role, environment, writable, image })
}

/// Sends the core a started helper's number, with its two pipes.
fn send_spawned(core: &mut Core, id: u32, report: &str, stdin: &crate::Input, stdout: &crate::Output) -> io::Result<()> {
    let bytes = encode_reply(&Reply::Spawned { id, report: report.to_owned() })?;
    core.channel.send_spawned(&bytes, stdin, stdout, &core.process)
}
