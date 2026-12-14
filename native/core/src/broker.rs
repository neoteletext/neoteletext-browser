//! The broker (decision 56): the program the user starts, and the one
//! process not confined. It starts the trusted core confined and serves
//! its requests: it reads file channels for it, only teletext and never
//! from the user's dot-folders, applications' data or the browser's own
//! folders (decision 88); opens web pages; holds the viewer key file's sealing key; tells the
//! launcher it started (decision 93) and that the version is healthy, reads the launcher's state for the
//! core, and gives the updater its staging folder and its one port
//! (`installation-and-updates.md` sections 3 and 5).
#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "file access: the broker: its own folders, the saved page it writes where the viewer chose, and its tests (DEC-7471 item 1)"
)]

use std::ffi::OsString;
use std::fs::File;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::io::{PipeWriter, Read as _, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use confine::Role;
use confine::broker::{ChooseKind, Declaration, Handlers, MAX_TEXT, Opening, Program, UpdaterGrant, read_opening, write_opening};
use confine::instance::{self, Instance};
use neoteletext::address::{self, Address};
use neoteletext::grants;
use neoteletext::launch::{self, Launch};
use neoteletext::settings as stored;
use protocol::local_access::LocalAccess;
use update::layout::{HEALTHY_LINE, LAUNCHED_VARIABLE, Layout, STARTED_LINE};
use update::platform::Platform;
use update::state::MAX_STATE;

use crate::source;
use crate::trusted_core::{given_addresses, given_local_access};

mod access;
mod file_log;

use access::{Access, Admission, Given};
use file_log::{Allowed, FileLog, Use};
use neoteletext::source::Refusal;

/// The trusted core's own flag: the broker starts this program again
/// with it (decision 56).
pub(crate) const CORE_FLAG: &str = "--core";

/// This release's version, in the program's own bytes, where the launcher
/// reads it from the signed file (`installation-and-updates.md` section 5).
static VERSION_MARK: &str = update::version_mark!(env!("NEOTELETEXT_VERSION"));

/// This program's version, read from its mark as the launcher reads it,
/// and the same as the one the trusted core reports to the interface.
fn version() -> Result<update::version::Version, String> {
    let marked = update::mark::own(VERSION_MARK).map_err(|refused| format!("this program's version: {refused}"))?;
    if update::version::Version::parse(crate::VERSION) != Some(marked) {
        return Err(format!("this program's mark says version {marked} and its report {}", crate::VERSION));
    }
    Ok(marked)
}

/// `--version`: the version on standard output, and nothing started.
pub(crate) fn print_version() -> Result<(), String> {
    let version = version()?;
    writeln!(std::io::stdout(), "neoteletext {version}").map_err(|error| format!("cannot write the version: {error}"))
}

/// The single-instance socket's name in the broker's folder.
const INSTANCE: &str = "instance";
/// The longest path a local-domain socket takes on macOS: `sun_path`'s 104
/// bytes, less the zero that ends it.
const MOST_SOCKET_PATH: usize = 103;
// Every address, and every link from outside that wraps one, passes a request.
const _: () = assert!(address::OUTSIDE_SCHEME.len() + protocol::MAX_ADDRESS <= MAX_TEXT, "an address fits a request");
/// What the viewer key file's sealing key is kept under in the platform's
/// secret store (VS-108): a name a person reading the store recognises.
const KEY_SERVICE: &str = "NeoTeletext viewer keys";
const KEY_ACCOUNT: &str = "viewer-keys.bin";
/// The cookie file's key's entry, deleted once (VS-603): nothing reads it.
const OLD_COOKIE_SERVICE: &str = "NeoTeletext cookie file";
const OLD_COOKIE_ACCOUNT: &str = "cookies.bin";

/// The exit status of a broker that ended because its launcher had gone,
/// which nothing reads: the launcher that would is gone. Not success, so a
/// log of it is not taken for a quit.
const LAUNCHER_GONE_EXIT: i32 = 1;

/// Sets what the core and the helpers inherit from the broker. Without
/// either the browser still works.
fn set_what_processes_inherit() {
    // A short slice, so that a thread a key, a sound message or a frame
    // wakes runs at once rather than after whatever else holds its
    // processor (RULE-64, RULE-65; DEC-6753). Without it, only later.
    #[cfg(target_os = "linux")]
    if let Err(error) = confine::scheduling::ask_for_short_slices() {
        eprintln!("neoteletext: the short scheduling slice was refused: {error}");
    }
    // Room for two pipes a helper where the system starts a program with
    // less (macOS gives 256).
    #[cfg(unix)]
    if let Err(error) = confine::raise_descriptor_limit() {
        eprintln!("neoteletext: the limit on open files could not be raised: {error}");
    }
}

/// The broker (decision 56): the program the user starts, and the one
/// process not confined. It starts the trusted core confined, then serves
/// its requests until it ends.
pub(crate) fn broker() -> Result<(), String> {
    // Before anything is started, read or made: without a Wayland display
    // the browser does not run, and says why (DEC-7604 items 1 and 2).
    #[cfg(target_os = "linux")]
    confine::display::require_wayland(tell_desktop)?;
    let given: Vec<OsString> = std::env::args_os().skip(1).collect();
    // First of all: a registered link or file allows one argument, and no
    // switch takes effect with it (REQ-1673). A launch refused opens nothing.
    let launched = launch::read(&given).map_err(|refused| format!("this start was refused: {refused}"))?;
    // A launcher killed outright ends the browser too (TODO-2006): the
    // trusted core hears this broker end and ends, and each helper with
    // the pipe the core held to it.
    update::layout::when_launcher_gone(|| {
        eprintln!("neoteletext: the launcher has gone, and the browser ends with it");
        std::process::exit(LAUNCHER_GONE_EXIT);
    });
    tell_launcher_started();
    let program = std::env::current_exe().map_err(|error| format!("cannot find this program: {error}"))?;
    let programs = program.parent().ok_or("this program has no directory")?.to_path_buf();
    let settings = stored::folder().ok_or("there is no folder for the settings")?;
    neoteletext::make_folder(&settings).map_err(|error| format!("{}: {error}", settings.display()))?;
    let own_folder = grants::folder(&settings).ok_or("there is no folder for the broker's files")?;
    neoteletext::make_folder(&own_folder).map_err(|error| format!("{}: {error}", own_folder.display()))?;
    let (links, files) = what_it_names(&launched, &given);
    let place = instance_place(&own_folder);
    // Something to open, and a browser running: it opens there (DEC-1551
    // item 7). A start that names nothing runs as it always has.
    if let Some(place) = &place
        && !(links.is_empty() && files.is_empty())
        && hand_over(place, &links, &files)
    {
        return Ok(());
    }
    let access = Arc::new(Mutex::new(Access::load(Some(own_folder.clone()), grants::now())));
    for file in &files {
        lock(&access).name(Path::new(file), true);
    }
    let (openings_reader, openings_writer) = std::io::pipe().map_err(|error| format!("cannot make a pipe: {error}"))?;
    let openings_writer = Arc::new(Mutex::new(openings_writer));
    if let Some(place) = &place {
        listen(place, &access, &openings_writer);
    }
    set_what_processes_inherit();
    // The local addresses allowed, read here from the broker's own command
    // line by the core's own reader, for the broker's judging of every
    // connection (DEC-7502 item 3).
    let local_access = given_local_access(given.iter().map(|argument| argument.to_string_lossy().into_owned()));
    let mut arguments = vec![OsString::from(CORE_FLAG)];
    arguments.extend(given);
    let environment = confine::environment(Role::Core);
    let core = confine::broker::start_core(&program, &arguments, &settings, &environment).map_err(|error| format!("cannot start the trusted core: {error}"))?;
    let version = version()?;
    eprintln!("neoteletext: version {version}; the trusted core started confined: {}", core.report);
    #[cfg(feature = "links")]
    let last_opened = std::cell::Cell::new(None);
    #[cfg(feature = "links")]
    let open_web = |address: &str| paced(&last_opened, Instant::now(), || web_opener::open(address).map_err(|error| error.to_string()));
    // With links compiled out the core never asks; if it does, it is refused.
    #[cfg(not(feature = "links"))]
    let open_web = |_: &str| Err(String::from("links are compiled out"));
    let chooser = Chooser {
        program: chooser_program(&programs),
        access: Arc::clone(&access),
        openings: openings_writer,
        open: Arc::new(AtomicBool::new(false)),
        picture: Arc::new(Mutex::new(None)),
        save: Arc::new(Mutex::new(None)),
        font: Arc::new(Mutex::new(None)),
    };
    // Every file read or written for the core, and every refusal (REQ-7506).
    let file_log = Arc::new(Mutex::new(FileLog::default()));
    let read_source = |path: &Path| read_given(path, &access, &places(), &file_log);
    let read_script = |path: &Path, name: &str| read_script_given(path, name, &access, &places(), &file_log);
    let (chosen_picture, chosen_save) = (Arc::clone(&chooser.picture), Arc::clone(&chooser.save));
    let picture_log = Arc::clone(&file_log);
    let read_picture = move |path: &Path| read_chosen_picture(path, &chosen_picture, &places(), &picture_log);
    let chosen_font = Arc::clone(&chooser.font);
    let font_log = Arc::clone(&file_log);
    let read_font = move |path: &Path| read_chosen_font(path, &chosen_font, &places(), &font_log);
    let save_log = Arc::clone(&file_log);
    let save = move |kind: ChooseKind, bytes: &[u8]| save_chosen(kind, bytes, &chosen_save, &places(), &save_log);
    let openings_reader = std::cell::Cell::new(Some(file_of(openings_reader)));
    let declared_access = Arc::clone(&access);
    let declared = move |declaration: Declaration| lock(&declared_access).declare(&declaration, home().as_deref(), Instant::now());
    // Asked now, on a thread, so that the answer is in by the time the core
    // asks for the interface (REQ-754).
    #[cfg(target_os = "linux")]
    let motion = ReducedMotion::ask(&chooser.program);
    #[cfg(target_os = "linux")]
    let environment = |role: Role| with_reduced_motion(role, confine::environment(role), motion.reduced());
    #[cfg(not(target_os = "linux"))]
    let environment = confine::environment;
    // Made the first time a script host is started, and kept for the
    // broker's life (TODO-7704).
    let script_image = std::sync::OnceLock::new();
    let script_image = || script_image.get_or_init(make_script_image).as_ref();
    let handlers = Handlers {
        read_source: &read_source,
        read_script: &read_script,
        open_web: &open_web,
        environment: &environment,
        viewer_keys_key: &viewer_keys_key,
        healthy: &tell_launcher_healthy,
        update_state: &launcher_state,
        updater: &updater_grant,
        choose: &|kind, parent, keep| chooser.start(kind, parent, keep),
        openings: &|| openings_reader.take(),
        read_picture: &read_picture,
        read_font: &read_font,
        save: &save,
        declared: Arc::new(declared),
        connections: &|program, arguments, udp_port| connections(program, arguments, udp_port, local_access.as_ref()),
        script_image: &script_image,
        realtime_kit: &realtime_kit,
    };
    let exit = confine::broker::serve(core, &programs, &handlers).map_err(|error| format!("cannot wait for the trusted core: {error}"))?;
    if exit.success { Ok(()) } else { Err(format!("the trusted core ended abnormally ({exit})")) }
}

/// The image of the script engine's snapshot after the prelude that every
/// script host maps copy-on-write (TODO-7704): sealed, so that no script
/// host can change what the others map (`sandboxing.md` section 17.5).
/// Linux alone; elsewhere, or if it cannot be made, none, and each script
/// host copies the snapshot into its own memory, as it does when given
/// none.
fn make_script_image() -> Option<confine::SharedImage> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let snapshot = neoteletext_script_snapshot::snapshot()?;
    confine::SharedImage::make(&snapshot.identity_hex(), snapshot.memory_bytes, snapshot.runs())
        .inspect_err(|error| eprintln!("neoteletext: script hosts copy the snapshot after the prelude, as its shared image cannot be made: {error}"))
        .ok()
}

/// The viewer key file's sealing key, read by the broker from the
/// platform's secret store, or made there the first time from the system's
/// random source (VS-108). The trusted core cannot reach the store. The
/// cookie file's key is deleted, if it is there: cookies are gone (VS-603).
fn viewer_keys_key() -> Result<Vec<u8>, String> {
    use ring::rand::SecureRandom as _;
    // Gone already, or a store that refuses: nothing reads it either way.
    let _ = secret_store::delete(OLD_COOKIE_SERVICE, OLD_COOKIE_ACCOUNT);
    if let Some(key) = secret_store::read(KEY_SERVICE, KEY_ACCOUNT).map_err(|error| error.to_string())? {
        return Ok(key.as_bytes().to_vec());
    }
    let mut made = vec![0_u8; confine::broker::SEALING_KEY_BYTES];
    let filled = ring::rand::SystemRandom::new().fill(&mut made);
    // Set to zero when it goes, on every path from here.
    let key = secret_store::Secret::new(made);
    filled.map_err(|_| String::from("no random source"))?;
    secret_store::write(KEY_SERVICE, KEY_ACCOUNT, key.as_bytes()).map_err(|error| error.to_string())?;
    Ok(key.as_bytes().to_vec())
}

fn lock(access: &Mutex<Access>) -> std::sync::MutexGuard<'_, Access> {
    access.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes the log's line for one file access (REQ-7506), and gives the
/// outcome on: what the core is told of a refusal is its one sentence.
fn logged<T>(log: &Mutex<FileLog>, used: Use, outcome: Result<(T, Allowed, PathBuf), (Refusal, PathBuf)>) -> Result<T, String> {
    let mut log = log.lock().unwrap_or_else(PoisonError::into_inner);
    match outcome {
        Ok((value, allowed, path)) => {
            log.record(used, &path, Ok(allowed));
            Ok(value)
        }
        Err((refusal, path)) => {
            log.record(used, &path, Err(refusal));
            Err(refusal.sentence().to_owned())
        }
    }
}

/// A file's bytes, read for the core only when `access` says it was given
/// (REQ-1698), then by the rules of decision 88 in `places`; every refusal in
/// one sentence. The table is not held while the file is read. The file is
/// opened first, no link followed anywhere in its path, and the table and
/// the rules judge where the file opened lies, so that nothing put at the
/// path between a look and the open is read (DEC-7471 item 2).
fn read_given(path: &Path, access: &Mutex<Access>, places: &source::Places, log: &Mutex<FileLog>) -> Result<Vec<u8>, String> {
    logged(log, Use::Channel, judge_given(path, access, places))
}

/// [`read_given`]'s read, with what allowed it or why it was refused, and
/// the path the log names: the file opened, or the path asked for.
fn judge_given(path: &Path, access: &Mutex<Access>, places: &source::Places) -> Result<(Vec<u8>, Allowed, PathBuf), (Refusal, PathBuf)> {
    let asked = |refusal| (refusal, path.to_path_buf());
    let canonical = path.canonicalize().map_err(|_| asked(Refusal::Missing))?;
    let opened = source::Opened::open(&canonical).map_err(|refusal| (refusal, canonical.clone()))?;
    let opened_at = opened.path().to_path_buf();
    let refused = |refusal| (refusal, opened_at.clone());
    let admission = lock(access).admit(&opened_at, Instant::now(), grants::now());
    let (expected, allowed) = match admission {
        Admission::Refused => return Err(refused(Refusal::NotGiven)),
        Admission::Granted(identity) => (Some(identity), Allowed::Grant),
        Admission::Fresh { by: Given::Named, .. } => (None, Allowed::Named),
        Admission::Fresh { by: Given::Declared, .. } => (None, Allowed::Declaration),
    };
    let (read, identity) = source::Source::read_opened(opened, places, expected).map_err(refused)?;
    match admission {
        Admission::Fresh { keep, .. } => lock(access).read(&opened_at, identity, keep, grants::now()),
        Admission::Granted(_) => lock(access).used(&opened_at, grants::now()),
        Admission::Refused => {}
    }
    Ok((read.into_bytes(), allowed, opened_at))
}

/// The script `name` of the page file at `path`, read for the core only
/// when that file's grant stands, which it does once the file was given
/// and read (the script API's specification section 12.7): from the
/// file's own folder and nowhere else, by `source::read_script`'s rules,
/// the grant judged by where the file opened lies (DEC-7471 item 2), and
/// held, as a channel's read is, to the file or folder it was taken of
/// (REQ-1698 item 1; finding P05-2 of the review of 3 December 2026).
fn read_script_given(path: &Path, name: &str, access: &Mutex<Access>, places: &source::Places, log: &Mutex<FileLog>) -> Result<Vec<u8>, String> {
    let judged = (|| {
        let canonical = path.canonicalize().map_err(|_| (Refusal::Missing, path.to_path_buf()))?;
        let given = source::Opened::open(&canonical).map_err(|refusal| (refusal, canonical.clone()))?.path().to_path_buf();
        let Admission::Granted(granted) = lock(access).admit(&given, Instant::now(), grants::now()) else {
            return Err((Refusal::NotGiven, given));
        };
        let folder = if given.is_dir() { given.clone() } else { given.parent().map_or_else(|| given.clone(), Path::to_path_buf) };
        let script = folder.join(name);
        source::read_script(&given, name, places, granted).map(|bytes| (bytes, Allowed::Grant, script.clone())).map_err(|refusal| (refusal, script))
    })();
    logged(log, Use::Script, judged)
}

/// The home folder, as `places` takes it.
fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).filter(|home| home.is_absolute())
}

/// The links and the files of this start: what a marked launch names, or the
/// addresses on an ordinary command line that are files.
fn what_it_names(launched: &Launch, given: &[OsString]) -> (Vec<String>, Vec<String>) {
    match launched {
        Launch::Link(link) => (vec![link.clone()], Vec::new()),
        Launch::File(file) => (Vec::new(), address::parse(file).ok().and_then(file_of_address).into_iter().collect()),
        Launch::Plain => {
            let text = given.iter().filter_map(|argument| argument.to_str()).map(str::to_owned);
            let files = given_addresses(text).iter().filter_map(|given| address::parse(given).ok()).filter_map(file_of_address).collect();
            (Vec::new(), files)
        }
    }
}

fn file_of_address(address: Address) -> Option<String> {
    address.file.and_then(|path| path.to_str().map(str::to_owned))
}

/// Where the single-instance channel is: a pipe's name on Windows, for this
/// user; on Linux the runtime folder, which neither of the roles allowed
/// local sockets can see (`confine/src/linux/runtime.rs`), and with none no
/// channel; on macOS the broker's own folder, as every profile denies the
/// network's operations, these among them.
fn instance_place(own_folder: &Path) -> Option<PathBuf> {
    if cfg!(windows) {
        let user = std::env::var_os("USERNAME")?;
        let mut name = OsString::from(r"\\.\pipe\NeoTeletext-");
        name.push(user);
        return Some(PathBuf::from(name));
    }
    if cfg!(target_os = "linux") {
        return std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|folder| folder.is_absolute()).map(|folder| folder.join("neoteletext-instance"));
    }
    short_place(own_folder, std::env::var_os("TMPDIR").map(PathBuf::from).as_deref())
}

/// `instance` in `own_folder`, or, under a home too deep for a socket's
/// path, a name made from that folder in the user's own temporary folder,
/// which no other user can enter.
fn short_place(own_folder: &Path, temporary: Option<&Path>) -> Option<PathBuf> {
    let place = own_folder.join(INSTANCE);
    if place.as_os_str().len() <= MOST_SOCKET_PATH {
        return Some(place);
    }
    let mut name = DefaultHasher::new();
    own_folder.hash(&mut name);
    Some(temporary.filter(|folder| folder.is_absolute())?.join(format!("neoteletext-{:016x}", name.finish())))
}

/// Hands `links` and `files` to the browser running at `place`: false when
/// none answers. At most what one opening may name goes.
fn hand_over(place: &Path, links: &[String], files: &[String]) -> bool {
    let mut stream = match instance::connect(place) {
        Ok(stream) => stream,
        // Served by another account, which made it first: said, never
        // handed anything (security review of 3 December 2026, finding P05-1).
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            eprintln!("neoteletext: {error}");
            return false;
        }
        Err(_) => return false,
    };
    write_opening(&mut stream, &Opening::Outside { links: links.to_vec(), files: files.to_vec() }).is_ok()
}

/// Hears second starts, on a thread of their own. What arrives may come from
/// any program that reaches the channel, so it is read strictly, a file is
/// allowed only as if it were on this broker's command line, and a link goes
/// to the core, which checks it again (REQ-1672 item 10).
fn listen(place: &Path, access: &Arc<Mutex<Access>>, openings: &Arc<Mutex<PipeWriter>>) {
    let instance = match Instance::bind(place) {
        Ok(instance) => instance,
        Err(error) => {
            eprintln!("neoteletext: another start cannot hand this browser anything: {error}");
            return;
        }
    };
    let (access, openings) = (Arc::clone(access), Arc::clone(openings));
    std::thread::spawn(move || {
        while let Ok(mut stream) = instance.next() {
            match read_opening(&mut stream) {
                Ok(opening @ Opening::Outside { .. }) => {
                    let Opening::Outside { files, .. } = &opening else { continue };
                    for file in files {
                        if let Some(path) = address::parse(file).ok().and_then(|address| address.file) {
                            lock(&access).name(&path, true);
                        }
                    }
                    send_opening(&openings, &opening);
                }
                _ => eprintln!("neoteletext: another start sent something that is not an opening, which is refused"),
            }
        }
    });
}

fn send_opening(openings: &Mutex<PipeWriter>, opening: &Opening) {
    let mut pipe = openings.lock().unwrap_or_else(PoisonError::into_inner);
    if let Err(error) = write_opening(&mut *pipe, opening) {
        eprintln!("neoteletext: the trusted core was not told of an opening: {error}");
    }
}

/// The chooser (DEC-1551 item 1): its program, and what its answer changes.
struct Chooser {
    program: PathBuf,
    access: Arc<Mutex<Access>>,
    openings: Arc<Mutex<PipeWriter>>,
    /// A dialog is open: one at a time.
    open: Arc<AtomicBool>,
    /// The picture last chosen to convert: the one file a picture read
    /// may name (`docs/picture-tools.md`).
    picture: Arc<Mutex<Option<PathBuf>>>,
    /// Where the user last chose to save a converted page, and as what:
    /// written once, then forgotten.
    save: Arc<Mutex<Option<ChosenSave>>>,
    /// The font for pictures last chosen, and for which language: the one
    /// file a font read may name (renderer parity PAR-35).
    font: Arc<Mutex<Option<(ChooseKind, PathBuf)>>>,
}

impl Chooser {
    /// Shows the dialog on a thread of its own, so that the core goes on
    /// being served, and answers now. The choice arrives on the pipe.
    fn start(&self, kind: ChooseKind, parent: &str, keep: bool) -> Result<(), String> {
        if self.open.swap(true, Ordering::SeqCst) {
            return Err(String::from("a file dialog is already open"));
        }
        let start_in = lock(&self.access).last_folder();
        let mut command = Command::new(&self.program);
        command.arg(kind.argument()).arg(parent).arg(start_in.as_deref().unwrap_or(Path::new(""))).stdin(Stdio::null()).stdout(Stdio::piped());
        let (access, openings, open) = (Arc::clone(&self.access), Arc::clone(&self.openings), Arc::clone(&self.open));
        let (picture, save, font) = (Arc::clone(&self.picture), Arc::clone(&self.save), Arc::clone(&self.font));
        std::thread::spawn(move || {
            if let Some(path) = ask_chooser(command) {
                if keep {
                    let folder = if kind == ChooseKind::Folder { Some(path.as_path()) } else { path.parent() };
                    lock(&access).set_last_folder(folder);
                }
                // A picture is read only as a picture, and a place to save
                // is written once: neither is a grant to read as a channel.
                match kind {
                    ChooseKind::Picture => *picture.lock().unwrap_or_else(PoisonError::into_inner) = Some(path.clone()),
                    // A font likewise, read only as a font of its kind.
                    ChooseKind::RegisFont | ChooseKind::NaplpsFont => *font.lock().unwrap_or_else(PoisonError::into_inner) = Some((kind, path.clone())),
                    ChooseKind::SaveTti | ChooseKind::SaveT42 | ChooseKind::SaveRegis | ChooseKind::SaveNaplps => {
                        *save.lock().unwrap_or_else(PoisonError::into_inner) = ChosenSave::new(kind, &path);
                    }
                    ChooseKind::File | ChooseKind::Folder | ChooseKind::Bookmarks => lock(&access).name(&path, keep),
                }
                if let Some(path) = path.to_str().map(str::to_owned) {
                    send_opening(&openings, &Opening::Chosen { kind, path });
                }
            }
            open.store(false, Ordering::SeqCst);
        });
        Ok(())
    }
}

/// The picture the user last chose to convert, when `path` names it, read
/// by the rules of a file channel (decision 88) but only as one of the five
/// picture formats; every refusal in one sentence.
fn read_chosen_picture(path: &Path, chosen: &Mutex<Option<PathBuf>>, places: &source::Places, log: &Mutex<FileLog>) -> Result<Vec<u8>, String> {
    let judged = (|| {
        let canonical = path.canonicalize().map_err(|_| (Refusal::Missing, path.to_path_buf()))?;
        let named = chosen.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if named.and_then(|named| named.canonicalize().ok()).as_deref() != Some(canonical.as_path()) {
            return Err((Refusal::NotChosen, canonical));
        }
        source::read_picture(&canonical, places).map(|bytes| (bytes, Allowed::Chosen, canonical.clone())).map_err(|refusal| (refusal, canonical))
    })();
    logged(log, Use::Picture, judged)
}

/// Where the user chose to save a page, as the choice was made (REQ-7503
/// item 1): the folder by its canonical path and its identity, and the
/// file's name in it.
#[derive(Debug)]
struct ChosenSave {
    kind: ChooseKind,
    folder: PathBuf,
    identity: confine::FileIdentity,
    name: OsString,
}

impl ChosenSave {
    /// The choice of `path` to save a page of `kind`: nothing when its folder
    /// cannot be opened without a link, so that the save is refused.
    fn new(kind: ChooseKind, path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_os_string();
        let folder = path.parent()?.canonicalize().ok()?;
        let identity = source::Opened::open(&folder).ok().filter(source::Opened::is_folder)?.identity()?;
        Some(Self { kind, folder, identity, name })
    }
}

/// Writes `bytes` where the user last chose to save a page of `kind`, once:
/// the choice is forgotten whatever happens. The path is the system's save
/// dialog's, which asked before replacing a file. The folder is opened
/// again without a link at any step and must be the folder chosen, in no
/// refused place of decision 88; the file is made in that open folder, and
/// a link or a file with a second name in its place is refused rather than
/// written through (REQ-7503).
fn save_chosen(kind: ChooseKind, bytes: &[u8], chosen: &Mutex<Option<ChosenSave>>, places: &source::Places, log: &Mutex<FileLog>) -> Result<(), String> {
    let taken = chosen.lock().unwrap_or_else(PoisonError::into_inner).take();
    let Some(chosen) = taken.filter(|chosen| chosen.kind == kind) else {
        return Err(String::from("no place to save was chosen"));
    };
    let shown = chosen.folder.join(&chosen.name);
    let refusing = |refusal: Refusal| {
        log.lock().unwrap_or_else(PoisonError::into_inner).record(Use::Save, &shown, Err(refusal));
        let why = match refusal {
            Refusal::Link | Refusal::HardLinked | Refusal::NotAFile => "it is a link, has a second name or is not a file",
            _ => "its folder is not the one chosen or is not one this browser writes in",
        };
        format!("{}: not written, as {why}", shown.display())
    };
    let folder = source::Opened::open(&chosen.folder).map_err(refusing)?;
    if !folder.is_folder() {
        return Err(refusing(Refusal::NotAFile));
    }
    if folder.identity() != Some(chosen.identity) {
        return Err(refusing(Refusal::NotTheSameFile));
    }
    if places.refuses(folder.path()) {
        return Err(refusing(Refusal::RefusedPlace));
    }
    let mut file = folder.create_in(&chosen.name).map_err(refusing)?;
    log.lock().unwrap_or_else(PoisonError::into_inner).record(Use::Save, &shown, Ok(Allowed::Chosen));
    file.set_len(0).and_then(|()| file.write_all(bytes)).and_then(|()| file.flush()).map_err(|error| format!("{}: {error}", shown.display()))
}

/// The font for pictures the user last chose (renderer parity PAR-35), when
/// `path` names it, read by the rules of a file channel (decision 88) within
/// its language's bound, which is checked before the file is read whole:
/// the decoders parse it, never the core or the broker.
fn read_chosen_font(path: &Path, chosen: &Mutex<Option<(ChooseKind, PathBuf)>>, places: &source::Places, log: &Mutex<FileLog>) -> Result<Vec<u8>, String> {
    let judged = (|| {
        let canonical = path.canonicalize().map_err(|_| (Refusal::Missing, path.to_path_buf()))?;
        let named = chosen.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let Some((kind, named)) = named.and_then(|(kind, named)| Some((kind, named.canonicalize().ok()?))) else { return Err((Refusal::NotChosen, canonical)) };
        if named != canonical {
            return Err((Refusal::NotChosen, canonical));
        }
        let most = if kind == ChooseKind::NaplpsFont { protocol::regis::MAX_NAPLPS_FONT_BYTES } else { protocol::regis::MAX_REGIS_FONT_BYTES };
        source::read_font(&canonical, places, most).map(|bytes| (bytes, Allowed::Chosen, canonical.clone())).map_err(|refusal| (refusal, canonical))
    })();
    logged(log, Use::Font, judged)
}

/// What the chooser printed, bounded, read as one absolute path; nothing when
/// the user cancelled or it failed.
fn ask_chooser(mut command: Command) -> Option<PathBuf> {
    // Started so that it holds no helper's pipe ends while its dialog is
    // open (finding P07-2).
    let mut child = confine::start_beside_helpers(&mut command).map_err(|error| eprintln!("neoteletext: cannot start the file dialog: {error}")).ok()?;
    let mut printed = Vec::new();
    let read = child.stdout.take().map(|output| output.take((MAX_TEXT as u64).saturating_add(1)).read_to_end(&mut printed));
    let status = child.wait().ok()?;
    read?.ok()?;
    if !status.success() || printed.len() > MAX_TEXT {
        return None;
    }
    let path = PathBuf::from(String::from_utf8(printed).ok()?);
    path.is_absolute().then_some(path)
}

/// How long the interface's start waits for the desktop's reduced-motion
/// preference, at most: a portal already running answers in milliseconds,
/// one the session bus must start first can take longer, and a window
/// should not wait for a preference about its animations. Unanswered by
/// then, the interface moves as it always did.
#[cfg(target_os = "linux")]
const MOTION_DEADLINE: std::time::Duration = std::time::Duration::from_secs(1);

/// The desktop's reduced-motion preference on Linux (REQ-754), read for
/// the interface, which reaches no session bus (decision 86), by the
/// chooser, the browser's one holder of the desktop portal, which the broker
/// starts unconfined beside itself. Asked once, at the broker's start; a
/// change is followed at the browser's next start (DEC-2424).
#[cfg(target_os = "linux")]
struct ReducedMotion {
    answer: Mutex<Option<std::sync::mpsc::Receiver<bool>>>,
    known: std::sync::OnceLock<bool>,
}

#[cfg(target_os = "linux")]
impl ReducedMotion {
    /// Starts the chooser asking, on a thread of its own.
    fn ask(chooser: &Path) -> Self {
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut command = Command::new(chooser);
        command.arg(confine::broker::REDUCED_MOTION_ARGUMENT).stdin(Stdio::null()).stdout(Stdio::piped());
        std::thread::spawn(move || {
            let _ = sender.send(ask_reduced_motion(command));
        });
        Self { answer: Mutex::new(Some(receiver)), known: std::sync::OnceLock::new() }
    }

    /// The answer, waited for at most `MOTION_DEADLINE` the first time and
    /// kept; no preference if none came.
    fn reduced(&self) -> bool {
        *self.known.get_or_init(|| {
            let receiver = self.answer.lock().unwrap_or_else(PoisonError::into_inner).take();
            receiver.and_then(|receiver| receiver.recv_timeout(MOTION_DEADLINE).ok()).unwrap_or(false)
        })
    }
}

/// What the chooser printed, believed only as the one answer that means
/// reduced motion, and only when it ended well; anything else, or a chooser
/// that cannot start, is no preference. Its test is Unix's.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn ask_reduced_motion(mut command: Command) -> bool {
    use confine::broker::REDUCED_MOTION_ANSWER;
    let Ok(mut child) = command.spawn().map_err(|error| eprintln!("neoteletext: cannot ask the desktop about reduced motion: {error}")) else {
        return false;
    };
    let mut printed = Vec::new();
    let most = u64::try_from(REDUCED_MOTION_ANSWER.len()).unwrap_or(u64::MAX).saturating_add(1);
    let read = child.stdout.take().map(|output| output.take(most).read_to_end(&mut printed));
    let ended_well = child.wait().is_ok_and(|status| status.success());
    ended_well && read.is_some_and(|read| read.is_ok()) && printed == REDUCED_MOTION_ANSWER
}

/// A helper's environment, with the interface's told that motion is
/// reduced when it is: the broker's own word, never a variable passed on
/// from its own environment, which `confine::environment` does not pass.
#[cfg(any(target_os = "linux", test))]
fn with_reduced_motion(role: Role, mut environment: Vec<(OsString, OsString)>, reduced: bool) -> Vec<(OsString, OsString)> {
    if role == Role::Interface && reduced {
        environment.push((OsString::from(confine::broker::REDUCED_MOTION_VARIABLE), OsString::from(confine::broker::REDUCED_MOTION_VALUE)));
    }
    environment
}

/// The chooser's program: in a macOS bundle, its helper bundle, so that it
/// has no Dock icon of its own; beside the broker otherwise.
fn chooser_program(programs: &Path) -> PathBuf {
    let name = format!("neoteletext-chooser{}", std::env::consts::EXE_SUFFIX);
    let helper = programs.parent().map(|contents| contents.join("Helpers/NeoTeletextChooser.app/Contents/MacOS").join(&name));
    helper.filter(|helper| helper.is_file()).unwrap_or_else(|| programs.join(name))
}

/// The pipe's reading end as a file, to pass on.
#[cfg(unix)]
fn file_of(pipe: std::io::PipeReader) -> File {
    File::from(std::os::fd::OwnedFd::from(pipe))
}

/// The pipe's reading end as a file, to pass on.
#[cfg(windows)]
fn file_of(pipe: std::io::PipeReader) -> File {
    File::from(std::os::windows::io::OwnedHandle::from(pipe))
}

/// The places no file channel is read from (decision 88), taken afresh at
/// each read: beneath the home folder, every entry beginning with a dot;
/// the platform's folders of applications' data; and the browser's own
/// settings and update folders, the only ones the trusted core writes.
fn places() -> source::Places {
    let home = home();
    let mut refused: Vec<PathBuf> = stored::folder().into_iter().collect();
    // The broker's own files, which are no channel.
    refused.extend(stored::folder().as_deref().and_then(grants::folder));
    refused.extend(Platform::this().and_then(|platform| Layout::for_user(platform.family(), None)).map(|layout| layout.root));
    refused.extend(installation().map(|layout| layout.root));
    if cfg!(target_os = "macos") {
        refused.extend(home.as_ref().map(|home| home.join("Library")));
    }
    // Windows' folders of applications' data, and on Linux those that the
    // XDG variables move out of the home folder's dot-entries.
    let data = if cfg!(windows) {
        ["APPDATA", "LOCALAPPDATA"].as_slice()
    } else {
        ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME", "XDG_CACHE_HOME"].as_slice()
    };
    refused.extend(data.iter().filter_map(std::env::var_os).map(PathBuf::from).filter(|folder| folder.is_absolute()));
    source::Places::new(home, refused)
}

/// The installation this broker belongs to, when a launcher started it.
fn installation() -> Option<Layout> {
    std::env::var_os(LAUNCHED_VARIABLE)?;
    let program = std::env::current_exe().ok()?;
    Layout::of_program(Platform::this()?.family(), &program)
}

/// Tells the launcher, on the broker's standard output, that the version
/// is healthy (section 3.2).
///
/// # Errors
/// When no launcher started the browser, or the pipe fails.
fn tell_launcher_healthy() -> Result<(), String> {
    installation().ok_or("no launcher started this browser")?;
    let mut output = std::io::stdout().lock();
    output.write_all(HEALTHY_LINE.as_bytes()).and_then(|()| output.flush()).map_err(|error| format!("cannot tell the launcher: {error}"))
}

/// Tells the launcher, on the broker's standard output, that the program
/// has started, before the trusted core is (decision 93): its health
/// deadline begins. Only when a launcher started the browser; a failed
/// write is ignored, and the launcher's start deadline then ends the
/// trial.
/// Shows `text` under `heading` on the desktop as a critical notification
/// (DEC-7604 item 2); a session with no bus or no notification service is
/// told on standard error alone.
#[cfg(target_os = "linux")]
fn tell_desktop(heading: &str, text: &str) {
    if let Err(error) = dbus::notify_critical(confine::display::APPLICATION, confine::display::DESKTOP_ENTRY, heading, text) {
        eprintln!("neoteletext: the desktop could not be told that X11 is not supported: {error}");
    }
}

/// RealtimeKit's bus name, object and interface
/// (`org.freedesktop.RealtimeKit1.xml`, rtkit 0.13).
#[cfg(target_os = "linux")]
const REALTIME_KIT: &str = "org.freedesktop.RealtimeKit1";
#[cfg(target_os = "linux")]
const REALTIME_KIT_PATH: &str = "/org/freedesktop/RealtimeKit1";

/// The longest the broker waits for RealtimeKit's answer: it asks polkit,
/// which answers a call that asks no person within milliseconds, and the
/// broker serves nothing else meanwhile, so a service that hangs costs the
/// core a second's wait at most, once, and the thread falls back to its
/// nice value.
#[cfg(target_os = "linux")]
const REALTIME_KIT_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// Asks RealtimeKit, on the system bus, to give thread `thread` of process
/// `process` (both as the broker's process namespace numbers them) the
/// round-robin real-time policy at `priority` (`MakeThreadRealtimeWithPID`;
/// DEC-8106), as PipeWire and PulseAudio ask for their own threads. It
/// grants a process of the user's in an active local session, up to its
/// own ceilings, and only once the process's `RLIMIT_RTTIME` is set within
/// them, which the broker has done.
#[cfg(target_os = "linux")]
fn realtime_kit(process: u32, thread: u32, priority: u32) -> Result<(), String> {
    let mut bus = dbus::Connection::system().map_err(|error| format!("no system bus: {error}"))?;
    let call = dbus::Message::method_call(
        REALTIME_KIT,
        REALTIME_KIT_PATH,
        REALTIME_KIT,
        "MakeThreadRealtimeWithPID",
        vec![dbus::Value::Uint64(u64::from(process)), dbus::Value::Uint64(u64::from(thread)), dbus::Value::Uint32(priority)],
    );
    bus.call_within(call, REALTIME_KIT_WAIT).map(|_| ()).map_err(|error| error.to_string())
}

/// Elsewhere the threads raise themselves (DEC-8106), and the broker never
/// asks.
#[cfg(not(target_os = "linux"))]
fn realtime_kit(_process: u32, _thread: u32, _priority: u32) -> Result<(), String> {
    Err(String::from("RealtimeKit is a Linux desktop's service"))
}

fn tell_launcher_started() {
    if installation().is_some() {
        let _ = write_started(&mut std::io::stdout().lock());
    }
}

/// Writes the started line to `output`, as the healthy line is written.
fn write_started(output: &mut impl Write) -> std::io::Result<()> {
    output.write_all(STARTED_LINE.as_bytes()).and_then(|()| output.flush())
}

/// The launcher's state file's bytes, for the core.
///
/// # Errors
/// When no launcher started the browser, or the file cannot be read.
fn launcher_state() -> Result<Vec<u8>, String> {
    let layout = installation().ok_or("no launcher started this browser")?;
    update::files::read_bounded(&layout.state(), MAX_STATE).map_err(|error| format!("the launcher's state: {error}"))
}

/// The updater's staging folder and port, by the broker's own rules:
/// where this installation keeps it, and the update host's port or the
/// port of the proxy the core names (`--proxy URL`).
///
/// # Errors
/// When no launcher installed the browser, or the proxy is not one.
fn updater_grant(arguments: &[String]) -> Result<UpdaterGrant, String> {
    let layout = installation().ok_or("no launcher installed this browser, so it does not update itself")?;
    let staging = layout.staging();
    std::fs::create_dir_all(&staging).map_err(|error| format!("{}: {error}", staging.display()))?;
    match arguments {
        [] => {}
        [flag, proxy] if flag == "--proxy" => {
            neoteletext_web::proxy::parse_proxy(proxy).ok_or("the proxy is not one")?;
        }
        _ => return Err(String::from("the updater takes a proxy and nothing else")),
    }
    Ok(UpdaterGrant { staging })
}

/// What a helper the broker connects for may reach (DEC-7502 item 3): read
/// from the arguments the core started it with, by the helper's own
/// reader, with the local addresses this broker was itself started
/// allowing, which no core or helper can widen; the updater to its pinned
/// host alone.
fn connections(program: Program, arguments: &[String], udp_port: Option<u16>, access: Option<&LocalAccess>) -> Result<confine::broker::connect::Grant, String> {
    protocol::broker_rules::grant(program, arguments, udp_port, access, (release_identity::HOST, release_identity::PORT))
}

/// The least time between two web pages the broker opens for the core:
/// the interval the core keeps between hand-offs (requirement 17.9), one
/// constant for both (decision 88, finding F-61).
#[cfg(feature = "links")]
const OPEN_WEB_INTERVAL: std::time::Duration = std::time::Duration::from_millis(neoteletext::links::HANDOFF_INTERVAL_MILLISECONDS);

/// Opens a web page with `open` unless one was opened, at `last`, within
/// [`OPEN_WEB_INTERVAL`] of `now`: a compromised core cannot use the
/// system's web browser as a channel out faster than a link could.
#[cfg(feature = "links")]
fn paced(last: &std::cell::Cell<Option<Instant>>, now: Instant, open: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    if last.get().is_some_and(|last| now.saturating_duration_since(last) < OPEN_WEB_INTERVAL) {
        return Err(String::from("web pages are opened at most once every two seconds"));
    }
    last.set(Some(now));
    open()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Finding F-61: the broker opens a web page at most once in the
    /// interval the core keeps between hand-offs, whatever the core asks.
    #[cfg(feature = "links")]
    #[test]
    fn the_broker_opens_the_web_at_most_once_an_interval() {
        let last = std::cell::Cell::new(None);
        let opened = std::cell::Cell::new(0);
        let open = || {
            opened.set(opened.get() + 1);
            Ok(())
        };
        let start = Instant::now();
        assert_eq!(paced(&last, start, open), Ok(()));
        let soon = start + std::time::Duration::from_secs(1);
        assert!(paced(&last, soon, open).is_err(), "a second request a second later is refused");
        let later = start + std::time::Duration::from_millis(neoteletext::links::HANDOFF_INTERVAL_MILLISECONDS);
        assert_eq!(paced(&last, later, open), Ok(()), "one an interval later is opened");
        assert_eq!(opened.get(), 2);
    }
    use confine::broker::Program;

    /// REQ-1703 item 8: a home too deep for a socket's path still has a
    /// channel, in the user's temporary folder, the same at every start; an
    /// ordinary one stays in the broker's own folder. Without the short
    /// place a second start ran a second browser.
    #[cfg(unix)]
    #[test]
    fn a_deep_home_still_has_a_single_instance_channel() {
        let shallow = Path::new("/Users/a/Library/Application Support/NeoTeletext-broker");
        assert_eq!(short_place(shallow, Some(Path::new("/tmp"))).unwrap(), shallow.join(INSTANCE));
        let deep = Path::new("/private/tmp").join("a".repeat(MOST_SOCKET_PATH));
        let temporary = std::env::temp_dir();
        let place = short_place(&deep, Some(&temporary)).unwrap();
        assert!(place.as_os_str().len() <= MOST_SOCKET_PATH, "{}", place.display());
        assert!(place.starts_with(&temporary));
        assert_eq!(short_place(&deep, Some(&temporary)), Some(place.clone()), "the same each start");
        assert_ne!(short_place(&deep.join("x"), Some(&temporary)), Some(place.clone()), "each home its own");
        assert_eq!(short_place(&deep, None), None);
        let instance = Instance::bind(&place).unwrap();
        assert!(instance::connect(&place).is_ok(), "it binds and answers");
        drop(instance);
        let _ = std::fs::remove_file(&place);
    }

    /// Decision 93: the broker tells the launcher it started with the line
    /// the launcher waits for, whole and flushed.
    #[test]
    fn the_broker_says_started_with_the_launchers_line() {
        let mut output = std::io::BufWriter::new(Vec::new());
        write_started(&mut output).unwrap();
        assert_eq!(output.buffer(), b"", "flushed");
        assert_eq!(output.get_ref().as_slice(), STARTED_LINE.as_bytes());
        assert_eq!(STARTED_LINE, "started\n");
    }

    /// `installation-and-updates.md` section 5: the broker's bytes carry
    /// its version, which the launcher finds there.
    #[test]
    fn the_broker_carries_its_version() {
        let marked = update::mark::own(VERSION_MARK).unwrap();
        assert_eq!(Some(marked), update::version::Version::parse(crate::VERSION));
        assert_eq!(version(), Ok(marked));
    }

    #[test]
    fn a_helper_program_has_this_platforms_file_name() {
        let expected = if cfg!(windows) { "neoteletext-interface.exe" } else { "neoteletext-interface" };
        assert_eq!(Program::Interface.file_name(), expected);
    }

    /// Decision 56: the broker reads no file channel in a folder of the
    /// user's secrets for the core, however the path is written.
    #[cfg(unix)]
    #[test]
    fn the_broker_reads_no_secret_for_the_core() {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return };
        let ssh = home.join(".ssh");
        if !ssh.is_dir() {
            return;
        }
        let refused = read_within(&ssh.join("..").join(".ssh"), &super::places()).unwrap_err();
        assert_eq!(refused, REFUSAL);
    }

    use crate::source::{Places, REFUSAL};

    /// A log of its own for one call.
    fn log() -> Mutex<FileLog> {
        Mutex::new(FileLog::default())
    }

    /// The lines a log wrote, each without its time.
    #[cfg(unix)]
    fn lines(log: &Mutex<FileLog>) -> Vec<String> {
        let log = log.lock().unwrap();
        log.written_lines.iter().map(|line| line.split_once(" UTC: ").map_or_else(|| line.clone(), |(_, rest)| rest.to_owned())).collect()
    }

    /// REQ-7506: a declared read, a read through its grant, a refusal of a
    /// file nobody gave, of a refused place, of a hard link and of a file
    /// that is not teletext, and a save, each give exactly their line, and
    /// no line holds a byte of a file's contents. On the code before,
    /// nothing of file access was logged.
    #[cfg(unix)]
    #[test]
    fn every_file_access_is_logged_with_what_allowed_or_refused_it() {
        let home = home("log");
        let places = places(&home);
        let path = home.join("recordings/news.t42");
        write(&path, &recording());
        write(&home.join(".private/key.t42"), &recording());
        write(&home.join(".private/linked.t42"), &recording());
        write(&home.join("notes.txt"), b"my bank's PIN is 1234\n");
        std::fs::hard_link(home.join(".private/linked.t42"), home.join("linked.t42")).unwrap();
        let access = Mutex::new(Access::default());
        let log = log();
        assert!(read_given(&path, &access, &places, &log).is_err());
        lock(&access).declare(&Declaration { paths: vec![path.display().to_string()], keep: false }, None, Instant::now());
        assert!(read_given(&path, &access, &places, &log).is_ok());
        assert!(read_given(&path, &access, &places, &log).is_ok());
        for other in [home.join(".private/key.t42"), home.join("linked.t42"), home.join("notes.txt")] {
            lock(&access).name(&other, false);
            assert!(read_given(&other, &access, &places, &log).is_err());
        }
        let place = home.join("page.tti");
        let chosen = Mutex::new(ChosenSave::new(ChooseKind::SaveTti, &place));
        save_chosen(ChooseKind::SaveTti, b"PN,10000\n", &chosen, &places, &log).unwrap();
        let at = |path: &Path| path.display().to_string();
        assert_eq!(
            lines(&log),
            [
                format!("the trusted core: read a channel {}, refused: nobody gave it", at(&path)),
                format!("the trusted core: read a channel {}, allowed by the interface's declaration", at(&path)),
                format!("the trusted core: read a channel {}, allowed by its grant", at(&path)),
                format!("the trusted core: read a channel {}, refused: a place no file is read from or written to", at(&home.join(".private/key.t42"))),
                format!("the trusted core: read a channel {}, refused: it has a second name (a hard link)", at(&home.join("linked.t42"))),
                format!("the trusted core: read a channel {}, refused: not teletext", at(&home.join("notes.txt"))),
                format!("the trusted core: write a saved page {}, allowed as chosen in the dialog", at(&place)),
            ]
        );
        assert!(lines(&log).iter().all(|line| !line.contains("PIN") && !line.contains("PN,")), "no contents");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// A file's bytes as the broker reads one the user gave.
    fn read_within(path: &Path, places: &Places) -> Result<Vec<u8>, String> {
        let access = Mutex::new(Access::default());
        lock(&access).name(path, false);
        read_given(path, &access, places, &log())
    }

    /// REQ-1698, finding F-03: the core's word alone reads nothing, even a
    /// recording that DEC-981's checks would pass; the same file is read once
    /// the interface has declared it, and after that through its grant.
    #[test]
    fn the_broker_reads_nothing_nobody_gave_it() {
        let home = home("given");
        write(&home.join("recordings/news.t42"), &recording());
        let path = home.join("recordings/news.t42");
        let places = places(&home);
        let access = Mutex::new(Access::default());
        assert_eq!(read_given(&path, &access, &places, &log()), Err(REFUSAL.to_owned()));
        let declaration = Declaration { paths: vec![path.display().to_string()], keep: false };
        lock(&access).declare(&declaration, None, Instant::now());
        assert_eq!(read_given(&path, &access, &places, &log()).unwrap(), recording());
        assert_eq!(read_given(&path, &access, &places, &log()).unwrap(), recording(), "through its grant");
        std::fs::remove_file(&path).unwrap();
        write(&path, &recording());
        assert_eq!(read_given(&path, &access, &places, &log()), Err(REFUSAL.to_owned()), "another file at its path");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// The places of a test's home folder: its dot-entries, and its
    /// `settings` folder as the browser's own.
    fn places(home: &Path) -> Places {
        Places::new(Some(home.to_path_buf()), vec![home.join("settings")])
    }

    /// DEC-1551 item 1: the chooser's answer is one absolute path, whatever
    /// it prints; nothing printed is a cancel.
    #[cfg(unix)]
    #[test]
    fn the_chooser_is_believed_only_for_one_path() {
        let printing = |text: &str| {
            let mut command = Command::new("/bin/sh");
            command.arg("-c").arg(format!("printf '%s' '{text}'")).stdin(Stdio::null()).stdout(Stdio::piped());
            ask_chooser(command)
        };
        assert_eq!(printing("/home/a/news.t42"), Some(PathBuf::from("/home/a/news.t42")));
        assert_eq!(printing(""), None, "cancelled");
        assert_eq!(printing("relative/news.t42"), None);
        assert_eq!(printing(&"/a".repeat(MAX_TEXT)), None, "too long");
    }

    /// REQ-754: the chooser is believed that motion is reduced only when it
    /// prints the one answer and ends well.
    #[cfg(unix)]
    #[test]
    fn the_chooser_is_believed_only_for_its_one_answer() {
        let printing = |text: &str, status: u8| {
            let mut command = Command::new("/bin/sh");
            command.arg("-c").arg(format!("printf '%s' '{text}'; exit {status}")).stdin(Stdio::null()).stdout(Stdio::piped());
            ask_reduced_motion(command)
        };
        let answer = std::str::from_utf8(confine::broker::REDUCED_MOTION_ANSWER).unwrap();
        assert!(printing(answer, 0));
        assert!(!printing(answer, 1), "a chooser that failed");
        assert!(!printing("", 0), "no preference");
        for other in ["reduced\n", "reducedmotion", "1", "Reduced"] {
            assert!(!printing(other, 0), "{other}");
        }
        assert!(!ask_reduced_motion(Command::new("/nonexistent/neoteletext-chooser")), "no chooser");
    }

    /// REQ-754: only the interface is told, and only when motion is
    /// reduced.
    #[test]
    fn only_the_interface_is_told_motion_is_reduced() {
        let told = (OsString::from(confine::broker::REDUCED_MOTION_VARIABLE), OsString::from(confine::broker::REDUCED_MOTION_VALUE));
        let base = vec![(OsString::from("HOME"), OsString::from("/home/a"))];
        assert_eq!(with_reduced_motion(Role::Interface, base.clone(), true), vec![base[0].clone(), told]);
        assert_eq!(with_reduced_motion(Role::Interface, base.clone(), false), base);
        for role in [Role::Core, Role::Decoder, Role::Network, Role::Sound] {
            assert_eq!(with_reduced_motion(role, base.clone(), true), base, "{role:?}");
        }
    }

    /// A home folder of its own for one test, with the browser's settings
    /// folder in it, as the broker's places name them.
    /// In the build's own folder, on the disk, not under `TMPDIR`: whether
    /// a file made where one was removed takes its inode number depends on
    /// the file system (TODO-6629), so the test of a grant's file must not
    /// depend on where `TMPDIR` points.
    fn home(name: &str) -> PathBuf {
        let home = std::env::current_exe().unwrap().parent().unwrap().join(format!("neoteletext-broker-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("settings")).unwrap();
        home.canonicalize().unwrap()
    }

    /// Twenty packets of magazine 1 with good addresses: a T42 recording
    /// the engine's `detect` recognises.
    fn recording() -> Vec<u8> {
        use neoteletext_core::ecc::hamming84_encode;
        let mut bytes = Vec::new();
        for row in 0..20_u8 {
            bytes.extend([hamming84_encode(1 | ((row & 1) << 3)), hamming84_encode(row >> 1)]);
            bytes.extend([b' '; 40]);
        }
        bytes
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// Decision 88 (finding F-03): a link the core makes in the one folder
    /// it writes is not followed, to a secret or to a recording, and a
    /// hard link there is refused with the folder.
    #[cfg(unix)]
    #[test]
    fn a_link_the_core_made_in_its_folder_is_not_followed() {
        let home = home("link");
        write(&home.join(".ssh/id_test"), b"-----BEGIN OPENSSH PRIVATE KEY-----\n");
        write(&home.join("recordings/news.t42"), &recording());
        let folder = home.join("settings/channel");
        std::fs::create_dir_all(&folder).unwrap();
        std::os::unix::fs::symlink(home.join(".ssh/id_test"), folder.join("100.tti")).unwrap();
        std::os::unix::fs::symlink(home.join(".ssh/id_test"), home.join("settings/key.t42")).unwrap();
        std::fs::hard_link(home.join("recordings/news.t42"), home.join("settings/news.t42")).unwrap();
        let places = places(&home);
        assert_eq!(read_within(&folder, &places), Err(REFUSAL.to_owned()), "a folder holding a link to a secret");
        assert_eq!(read_within(&home.join("settings/key.t42"), &places), Err(REFUSAL.to_owned()), "a link to a secret");
        assert_eq!(read_within(&home.join("settings/news.t42"), &places), Err(REFUSAL.to_owned()), "a hard link in the core's folder");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// DEC-7471 item 2, REQ-3286: a folder of a granted file's path swapped
    /// for a symbolic link to a refused folder while the broker reads never
    /// makes it read the file there. A thread swaps the folder back and
    /// forth as fast as it can while the broker reads the granted file
    /// again and again; the test also holds that some reads met the link,
    /// so that the race was run. It passed on the code before too (none of
    /// 10,000 reads, 9,977 refused, on foundintelquiet4060 on 23 November
    /// 2026): the old open compared the opened file's own path with the
    /// one judged, so the race was not real; it stays as the guard.
    #[cfg(unix)]
    #[test]
    fn a_link_swapped_into_the_path_while_reading_reads_nothing_nobody_chose() {
        use std::sync::atomic::AtomicUsize;
        /// Reads tried, as REQ-3286's verification asks.
        const READS: usize = 10_000;
        let home = home("swap");
        let chosen = home.join("chosen");
        let secret = home.join(".secret");
        let mut secret_recording = recording();
        secret_recording[2] = b'S';
        write(&chosen.join("news.t42"), &recording());
        write(&secret.join("news.t42"), &secret_recording);
        let path = chosen.join("news.t42");
        let places = places(&home);
        let access = Mutex::new(Access::default());
        lock(&access).name(&path, false);
        let swapped_away = home.join("chosen-away");
        // The swapping runs while a read runs, and stops with the folder in
        // its place.
        let (started, ended) = (std::sync::Barrier::new(2), std::sync::Barrier::new(2));
        let (reading, finished) = (AtomicBool::new(false), AtomicBool::new(false));
        let (mut secret_reads, mut refused) = (0_usize, 0_usize);
        let swaps = AtomicUsize::new(0);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                loop {
                    started.wait();
                    if finished.load(Ordering::SeqCst) {
                        break;
                    }
                    while reading.load(Ordering::SeqCst) {
                        std::fs::rename(&chosen, &swapped_away).unwrap();
                        std::os::unix::fs::symlink(&secret, &chosen).unwrap();
                        std::fs::remove_file(&chosen).unwrap();
                        std::fs::rename(&swapped_away, &chosen).unwrap();
                        swaps.fetch_add(1, Ordering::Relaxed);
                    }
                    ended.wait();
                }
            });
            for _ in 0..READS {
                reading.store(true, Ordering::SeqCst);
                started.wait();
                match read_given(&path, &access, &places, &log()) {
                    Ok(bytes) if bytes == secret_recording => secret_reads += 1,
                    Ok(bytes) => assert_eq!(bytes, recording()),
                    Err(_) => refused += 1,
                }
                reading.store(false, Ordering::SeqCst);
                ended.wait();
            }
            finished.store(true, Ordering::SeqCst);
            started.wait();
        });
        eprintln!("{READS} reads, {} swaps: {secret_reads} read the refused file, {refused} refused", swaps.load(Ordering::Relaxed));
        assert_eq!(secret_reads, 0, "the broker read a refused file through a link swapped into the path");
        assert!(refused > 0, "no read met the link, so the race was not run");
        assert!(refused < READS, "no read was of the granted file");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// REQ-3286 item 4: a hard link in a chosen folder to a file in a
    /// refused place is a second path to that file, and is refused, as a
    /// granted file that gains a second name is. On the code before, both
    /// were read.
    #[cfg(unix)]
    #[test]
    fn a_hard_link_to_a_refused_file_is_not_read() {
        let home = home("hard");
        write(&home.join(".private/news.t42"), &recording());
        write(&home.join("recordings/news.t42"), &recording());
        std::fs::hard_link(home.join(".private/news.t42"), home.join("recordings/linked.t42")).unwrap();
        let places = places(&home);
        assert_eq!(read_within(&home.join("recordings/linked.t42"), &places), Err(REFUSAL.to_owned()), "a hard link to a refused file");
        assert_eq!(read_within(&home.join("recordings/news.t42"), &places).unwrap(), recording());
        let pages = home.join("pages");
        write(&pages.join("100.tti"), b"PN,10000\nOL,1,Hello\n");
        write(&home.join(".private/101.tti"), b"PN,10100\nOL,1,Secret\n");
        std::fs::hard_link(home.join(".private/101.tti"), pages.join("101.tti")).unwrap();
        assert_eq!(read_within(&pages, &places).unwrap(), b"PN,10000\nOL,1,Hello\n\n", "a folder's hard-linked file is left out");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// Decision 88: nothing under a dot-entry of the home folder is read,
    /// even bytes that look like teletext.
    #[test]
    fn a_dot_entry_under_home_is_refused() {
        let home = home("dot");
        write(&home.join(".netrc"), &recording());
        write(&home.join(".mozilla/profile/pages/100.tti"), b"PN,10000\nOL,1,Hello\n");
        let places = places(&home);
        assert_eq!(read_within(&home.join(".netrc"), &places), Err(REFUSAL.to_owned()));
        assert_eq!(read_within(&home.join(".mozilla/profile/pages"), &places), Err(REFUSAL.to_owned()));
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// Decision 88: a file the engine does not recognise is refused, in
    /// the same words as a missing one, so no answer tells which.
    #[test]
    fn a_file_that_is_not_teletext_is_refused() {
        let home = home("text");
        write(&home.join("Documents/notes.txt"), b"my bank's PIN is 1234\n");
        write(&home.join("Documents/letters/a.txt"), b"Dear Sir\n");
        let places = places(&home);
        assert_eq!(read_within(&home.join("Documents/notes.txt"), &places), Err(REFUSAL.to_owned()));
        assert_eq!(read_within(&home.join("Documents/letters"), &places), Err(REFUSAL.to_owned()), "a folder with no page file");
        assert_eq!(read_within(&home.join("Documents/missing.t42"), &places), Err(REFUSAL.to_owned()));
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// Decision 88: recordings, folders of page files and bookmarks files
    /// are read as before; a folder's other files are left out.
    #[test]
    fn teletext_and_bookmarks_files_are_read() {
        let home = home("read");
        write(&home.join("recordings/news.t42"), &recording());
        write(&home.join("recordings/pages/100.tti"), b"PN,10000\nOL,1,Hello\n");
        write(&home.join("recordings/pages/101.tti"), b"PN,10100\nOL,1,World\n");
        write(&home.join("recordings/pages/notes.txt"), b"not a page\n");
        write(&home.join("Documents/bookmarks.html"), b"<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<DL><p></DL>\n");
        write(&home.join("Documents/bookmarks-export.txt"), b"neoteletext-bookmarks 1\n");
        let places = places(&home);
        assert_eq!(read_within(&home.join("recordings/news.t42"), &places).unwrap(), recording());
        let pages = read_within(&home.join("recordings/pages"), &places).unwrap();
        assert_eq!(pages, b"PN,10000\nOL,1,Hello\n\nPN,10100\nOL,1,World\n\n");
        assert!(read_within(&home.join("Documents/bookmarks.html"), &places).is_ok());
        assert!(read_within(&home.join("Documents/bookmarks-export.txt"), &places).is_ok());
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// The picture converter (`docs/picture-tools.md`): only the picture
    /// last chosen in its dialog is read, and only when it starts as one of
    /// the five formats.
    #[test]
    fn only_the_chosen_picture_is_read_and_only_as_a_picture() {
        let home = home("picture");
        let places = Places::new(Some(home.clone()), vec![home.join("settings")]);
        let (picture, other, text) = (home.join("photo.png"), home.join("other.png"), home.join("notes.png"));
        let png = b"\x89PNG\r\n\x1a\n and the rest".to_vec();
        write(&picture, &png);
        write(&other, &png);
        write(&text, b"not a picture at all");
        let chosen = Mutex::new(None);
        assert!(read_chosen_picture(&picture, &chosen, &places, &log()).is_err(), "nothing chosen yet");
        *chosen.lock().unwrap() = Some(picture.clone());
        assert_eq!(read_chosen_picture(&picture, &chosen, &places, &log()).unwrap(), png);
        assert!(read_chosen_picture(&other, &chosen, &places, &log()).is_err(), "another file");
        *chosen.lock().unwrap() = Some(text.clone());
        assert!(read_chosen_picture(&text, &chosen, &places, &log()).is_err(), "not a picture");
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// A save is written once, where the user chose and as the kind chosen;
    /// a link in that place is not followed.
    #[test]
    fn a_page_is_saved_once_where_chosen() {
        let home = home("save");
        let places = places(&home);
        let place = home.join("page.tti");
        let chosen = Mutex::new(ChosenSave::new(ChooseKind::SaveTti, &place));
        assert!(save_chosen(ChooseKind::SaveT42, b"x", &chosen, &places, &log()).is_err(), "another kind");
        *chosen.lock().unwrap() = ChosenSave::new(ChooseKind::SaveTti, &place);
        save_chosen(ChooseKind::SaveTti, b"PN,10000\n", &chosen, &places, &log()).unwrap();
        assert_eq!(std::fs::read(&place).unwrap(), b"PN,10000\n");
        assert!(save_chosen(ChooseKind::SaveTti, b"again", &chosen, &places, &log()).is_err(), "once only");
        *chosen.lock().unwrap() = ChosenSave::new(ChooseKind::SaveTti, &place);
        save_chosen(ChooseKind::SaveTti, b"PN", &chosen, &places, &log()).unwrap();
        assert_eq!(std::fs::read(&place).unwrap(), b"PN", "a shorter page replaces the file whole");
        #[cfg(unix)]
        {
            let target = home.join("target.txt");
            write(&target, b"kept");
            let link = home.join("link.tti");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            *chosen.lock().unwrap() = ChosenSave::new(ChooseKind::SaveTti, &link);
            assert!(save_chosen(ChooseKind::SaveTti, b"over", &chosen, &places, &log()).is_err());
            assert_eq!(std::fs::read(&target).unwrap(), b"kept");
        }
        *chosen.lock().unwrap() = ChosenSave::new(ChooseKind::SaveTti, &home.join("settings/page.tti"));
        assert!(save_chosen(ChooseKind::SaveTti, b"PN", &chosen, &places, &log()).is_err(), "the browser's own folder");
        assert!(!home.join("settings/page.tti").exists());
        std::fs::remove_dir_all(&home).unwrap();
    }

    /// REQ-7503: a folder of the chosen path swapped for a link to another
    /// folder between the choice and the write leaves that folder untouched
    /// and the save refused, and a chosen name that is a hard link to
    /// another file is refused. On the code before, the write followed the
    /// link and wrote through the hard link.
    #[cfg(unix)]
    #[test]
    fn a_save_is_not_redirected_by_a_link_or_a_hard_link() {
        let home = home("save-swap");
        let places = places(&home);
        std::fs::create_dir_all(home.join("out")).unwrap();
        std::fs::create_dir_all(home.join("elsewhere")).unwrap();
        let chosen = Mutex::new(ChosenSave::new(ChooseKind::SaveTti, &home.join("out/page.tti")));
        std::fs::rename(home.join("out"), home.join("out-away")).unwrap();
        std::os::unix::fs::symlink(home.join("elsewhere"), home.join("out")).unwrap();
        assert!(save_chosen(ChooseKind::SaveTti, b"PN", &chosen, &places, &log()).is_err(), "through a link swapped in");
        assert!(!home.join("elsewhere/page.tti").exists(), "the other folder is untouched");
        std::fs::remove_file(home.join("out")).unwrap();
        std::fs::rename(home.join("out-away"), home.join("out")).unwrap();
        write(&home.join("target.txt"), b"kept");
        std::fs::hard_link(home.join("target.txt"), home.join("out/page.tti")).unwrap();
        *chosen.lock().unwrap() = ChosenSave::new(ChooseKind::SaveTti, &home.join("out/page.tti"));
        assert!(save_chosen(ChooseKind::SaveTti, b"PN", &chosen, &places, &log()).is_err(), "a hard link");
        assert_eq!(std::fs::read(home.join("target.txt")).unwrap(), b"kept");
        std::fs::remove_dir_all(&home).unwrap();
    }
}
