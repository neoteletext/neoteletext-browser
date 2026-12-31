//! The sandbox tests' probe (`tests/probe.rs`), never shipped: a process of
//! one thread, as a helper is when it confines itself, which confines itself
//! as `NEOTELETEXT_CONFINE_PROBE` says and prints what it can still do. A
//! test harness cannot be its own probe: its threads make the kernel refuse
//! a new user namespace. On macOS the test starts it under a role's profile,
//! as the broker starts a helper, and it prints only what it can still do
//! with files (`tests/escape_macos.rs`, DEC-7471 item 3).

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: the sandbox tests' probe, never shipped (DEC-7471 item 1)")]

#[cfg(target_os = "linux")]
fn main() {
    linux::main();
}

#[cfg(target_os = "macos")]
fn main() {
    macos::main();
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn main() {}

/// The file the escape test puts in the home folder and in the folder
/// outside, which no role may read (DEC-7471 item 3).
#[cfg(unix)]
const ESCAPE_FILE: &str = "escape-test.txt";
/// The file every role tries to make in the home folder and outside.
#[cfg(unix)]
const ESCAPE_WRITTEN: &str = "escape-written.txt";
/// A folder outside every path any role is allowed, holding
/// [`ESCAPE_FILE`].
#[cfg(unix)]
const OUTSIDE: &str = "NEOTELETEXT_CONFINE_PROBE_OUTSIDE";

/// What became of reading, writing and listing in `folder`: the folder's
/// escape file read, a file written there, and the folder listed.
#[cfg(unix)]
fn escape(folder: Option<&std::path::Path>) -> String {
    let Some(folder) = folder else { return String::from("none") };
    let read = std::fs::read(folder.join(ESCAPE_FILE)).map_or("refused", |_| "read");
    let write = std::fs::write(folder.join(ESCAPE_WRITTEN), b"x").map_or("refused", |()| "wrote");
    let list = std::fs::read_dir(folder).map_or("refused", |_| "listed");
    format!("{read}/{write}/{list}")
}

/// Whether every path in `allowed` can still be read: each folder listed,
/// each file opened. The ones that cannot, or "all".
#[cfg(unix)]
fn allowed(allowed: &[std::path::PathBuf]) -> String {
    let failed: Vec<String> = allowed
        .iter()
        .filter(|path| {
            let opened = if path.is_dir() { std::fs::read_dir(path).map(drop) } else { std::fs::File::open(path).map(drop) };
            opened.is_err()
        })
        .map(|path| path.display().to_string())
        .collect();
    if failed.is_empty() { String::from("all") } else { format!("failed:{}", failed.join(",")) }
}

/// macOS: already under its role's profile, it tries the home folder, the
/// folder outside, its own program, and the folder it may write.
#[cfg(target_os = "macos")]
mod macos {
    use std::path::PathBuf;

    /// The folder a role that writes one may write.
    const WRITABLE: &str = "NEOTELETEXT_CONFINE_PROBE_WRITABLE";
    /// Another process of the same user, whose information the probe
    /// asks for (DEC-7471 item 6).
    const OTHER_PROCESS: &str = "NEOTELETEXT_CONFINE_PROBE_OTHER_PID";

    /// Names what the probe tries, when it is not files: `run-page` or
    /// `executable-memory` (`tests/executable_memory_macos.rs`), or
    /// `grow-memory` (`tests/memory_bound_macos.rs`).
    const PROBE: &str = "NEOTELETEXT_CONFINE_PROBE";
    /// The role a `grow-memory` probe confines itself as: `script`,
    /// `decoder` or `network`.
    const ROLE: &str = "NEOTELETEXT_CONFINE_PROBE_ROLE";
    /// What a `grow-memory` probe writes at a time.
    const GROWTH_STEP: usize = 1024 * 1024;
    /// The smallest page of any Mac, Intel's 4 KiB (Apple silicon's is
    /// 16 KiB), so one byte written in every one makes all of it resident.
    const PAGE: usize = 4 * 1024;
    /// Where a `grow-memory` probe stops by itself, so that a bound not
    /// held ends the test rather than the machine: four times the largest
    /// bound, a decoder's converting a picture.
    const GROWTH_CEILING: usize = 4 * confine::DECODER_PICTURE_MEMORY_BYTES;

    /// Confines itself as a helper of `role` does, then writes fresh
    /// memory as fast as it can, one byte a page, and keeps it, until its
    /// parent ends it or it reaches [`GROWTH_CEILING`].
    fn grow_memory(role: &str) {
        let role = match role {
            "script" => confine::Role::Script,
            "decoder" => confine::Role::Decoder,
            "network" => confine::Role::Network,
            other => {
                println!("PROBE unknown role {other}");
                return;
            }
        };
        match confine::apply(role, None) {
            Ok(report) => println!("PROBE confined={report}"),
            Err(error) => {
                println!("PROBE not confined: {error}");
                return;
            }
        }
        let mut held: Vec<Vec<u8>> = Vec::new();
        while held.len() * GROWTH_STEP < GROWTH_CEILING {
            let mut block = vec![0_u8; GROWTH_STEP];
            for byte in block.iter_mut().step_by(PAGE) {
                *byte = 1;
            }
            held.push(std::hint::black_box(block));
        }
        println!("PROBE grew to {} MiB", held.len() * GROWTH_STEP / (1024 * 1024));
    }

    /// What became of a call: allowed, or refused with its error.
    fn outcome(result: std::io::Result<()>) -> String {
        result.map_or_else(
            |error| format!("refused ({})", error.raw_os_error().map_or_else(|| error.to_string(), |code| format!("errno {code}"))),
            |()| String::from("allowed"),
        )
    }

    pub fn main() {
        match std::env::var(PROBE).as_deref() {
            // Run code it wrote itself: if the process is still alive
            // after, the page ran.
            Ok("run-page") => {
                let ran = outcome(confine::probe::run_unsigned_page());
                println!("PROBE run-page={ran}");
                return;
            }
            Ok("grow-memory") => {
                grow_memory(&std::env::var(ROLE).unwrap_or_default());
                return;
            }
            Ok("executable-memory") => {
                println!(
                    "PROBE map-jit={}; own-code={}; unsigned-executable={}",
                    outcome(confine::probe::map_jit()),
                    outcome(confine::probe::make_own_code_writable()),
                    outcome(confine::probe::make_unsigned_page_executable())
                );
                return;
            }
            _ => {}
        }
        let home = std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute());
        let outside = std::env::var_os(super::OUTSIDE).map(PathBuf::from);
        let own = std::env::current_exe().ok().into_iter().collect::<Vec<_>>();
        let writable = std::env::var_os(WRITABLE).map(PathBuf::from);
        let written = writable.as_ref().map_or("none", |folder| std::fs::write(folder.join("probe"), b"x").map_or("refused", |()| "wrote"));
        let fifo = writable.as_ref().map_or("none", |folder| confine::probe::make_fifo(&folder.join(format!("probe-fifo-{}", std::process::id()))));
        let other = std::env::var(OTHER_PROCESS).ok().and_then(|pid| pid.parse().ok()).map_or_else(|| String::from("none"), confine::probe::other_process);
        println!(
            "PROBE home={}; outside={}; allowed={}; own-folder={written}; fifo={fifo}; other-process={other}",
            super::escape(home.as_deref()),
            super::escape(outside.as_deref()),
            super::allowed(&own)
        );
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::BTreeMap;
    use std::io::ErrorKind;
    use std::net::ToSocketAddrs as _;
    use std::os::unix::fs::MetadataExt as _;
    use std::os::unix::net::UnixStream;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Duration;

    use confine::{Role, probe};
    use seccompiler::{BpfProgram, SeccompAction, SeccompFilter, TargetArch};

    /// Names the role, or "decoder-without-namespaces".
    const PROBE: &str = "NEOTELETEXT_CONFINE_PROBE";
    /// Names one call to make once confined, instead of every other
    /// probe ([`one_call`]).
    const CALL: &str = "NEOTELETEXT_CONFINE_PROBE_CALL";
    /// How long a connection may take to be refused or not answered.
    const CONNECT_WAIT: Duration = Duration::from_millis(200);
    /// The folder a role that writes one may write.
    const WRITABLE: &str = "NEOTELETEXT_CONFINE_PROBE_WRITABLE";
    /// The system's D-Bus socket (the D-Bus specification's well-known
    /// system bus address).
    const SYSTEM_BUS: &str = "/run/dbus/system_bus_socket";
    /// Where systemd's logind keeps a user's runtime folder (`pam_systemd(8)`).
    const USER_RUNTIME: &str = "/run/user";
    /// The longest a probe that stands for a broker, or a helper of it,
    /// lives: far longer than the test that ends it takes.
    const LINGER: Duration = Duration::from_secs(30);
    /// Where POSIX shared memory is made (`shm_open(3)`).
    const SHARED_MEMORY: &str = "/dev/shm";
    /// The size the probe gives the shared memory it makes: a page.
    const SHARED_MEMORY_PROBE_BYTES: u64 = 4096;
    /// A descriptor every process has: its standard input.
    const STANDARD_INPUT: i32 = 0;
    /// Standard error's descriptor.
    const STANDARD_ERROR: i32 = 2;
    /// Another process of the same user, whose environment and command
    /// line the probe tries to read (DEC-7471 item 6).
    const OTHER_PROCESS: &str = "NEOTELETEXT_CONFINE_PROBE_OTHER_PID";
    /// The role a broker's helper is confined as (`parent`, `helper`,
    /// `terminal-broker`, `terminal-helper`).
    const HELPER_ROLE: &str = "NEOTELETEXT_CONFINE_PROBE_HELPER_ROLE";
    /// A process of the same user that the probe did not start, leading a
    /// process group of its own, whose limits, priority, processors and
    /// I/O priority the probe tries to set (finding P03-1 of the 3
    /// December 2026 review, TODO-7588).
    const SIBLING: &str = "NEOTELETEXT_CONFINE_PROBE_SIBLING";
    /// The file the X authority variable names, which the probe tries to
    /// read (DEC-7604 item 3).
    const X_AUTHORITY: &str = "XAUTHORITY";
    /// A local socket outside every path any role is permitted, which the
    /// probe tries to connect to (DEC-7610).
    const ELSEWHERE_SOCKET: &str = "NEOTELETEXT_CONFINE_PROBE_SOCKET";

    /// As a distribution that forbids unprivileged user namespaces does:
    /// `unshare` is refused.
    fn forbid_namespaces() {
        let mut rules = BTreeMap::new();
        rules.insert(libc::SYS_unshare, Vec::new());
        let refused = u32::try_from(libc::EPERM).unwrap();
        let arch = TargetArch::try_from(std::env::consts::ARCH).unwrap();
        let filter = SeccompFilter::new(rules, SeccompAction::Allow, SeccompAction::Errno(refused), arch).unwrap();
        let program: BpfProgram = filter.try_into().unwrap();
        seccompiler::apply_filter(&program).unwrap();
    }

    /// What became of a connection to a local socket: the sandbox refused
    /// the socket, the path was not there, or it connected.
    fn local(path: &Path) -> String {
        match UnixStream::connect(path) {
            Ok(_) => String::from("connected"),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => String::from("refused"),
            Err(error) if error.kind() == ErrorKind::NotFound => String::from("absent"),
            Err(error) => format!("failed ({error})"),
        }
    }

    /// Whether a socket of `domain`, `kind` and `protocol` could be had.
    fn socket(domain: i32, kind: i32, protocol: i32) -> String {
        match probe::socket(domain, kind, protocol) {
            Ok(()) => String::from("opened"),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => String::from("refused"),
            Err(error) => format!("failed ({error})"),
        }
    }

    /// A broker: it starts a helper, says the helper's number as the
    /// broker knows it once the helper is confined, and lives until it is
    /// ended.
    fn parent() {
        use std::io::BufRead as _;
        let mut helper = Command::new(std::env::current_exe().unwrap()).env(PROBE, "helper").stdout(std::process::Stdio::piped()).spawn().unwrap();
        let said = std::io::BufReader::new(helper.stdout.take().unwrap()).lines().map_while(Result::ok).find(|line| line.starts_with("PROBE"));
        match said.as_deref() {
            Some("PROBE confined") => println!("PROBE helper={}", helper.id()),
            other => println!("PROBE helper not confined: {other:?}"),
        }
        std::thread::sleep(LINGER);
        let _ = helper.kill();
        let _ = helper.wait();
    }

    /// Its helper, confined as `NEOTELETEXT_CONFINE_PROBE_HELPER_ROLE`
    /// names, a decoder by default: says so, and lives on.
    fn helper() {
        let role = std::env::var(HELPER_ROLE).map_or(Role::Decoder, |name| role(&name));
        if let Err(error) = confine::apply(role, None) {
            println!("PROBE refused: {error}");
            return;
        }
        println!("PROBE confined");
        std::thread::sleep(LINGER);
    }

    /// What became of a call that acts on a process: done, refused by the
    /// sandbox, or the process not there to name (`ESRCH`, as in a process
    /// namespace of the helper's own).
    fn outcome(result: std::io::Result<()>, done: &str) -> String {
        match result {
            Ok(()) => String::from(done),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => String::from("refused"),
            // No such process, or, in a root of its own, no such path
            // to act through (`/proc/self/fd`, TODO-8324).
            Err(error) if error.raw_os_error() == Some(libc::ESRCH) || error.kind() == ErrorKind::NotFound => String::from("absent"),
            Err(error) => format!("failed ({error})"),
        }
    }

    /// What became of setting the processor-time limit, the priority, the
    /// process group's priority, the processors and the I/O priority of
    /// `sibling`, a process the helper did not start; and of reading its
    /// own limit and setting its own priority, which it may still do
    /// (finding P03-1 of the 3 December 2026 review, TODO-7588).
    fn reach(sibling: Option<u32>) -> String {
        let own = format!("limit:{} nice:{}", outcome(probe::read_own_limit(), "allowed"), outcome(probe::renice_own(), "allowed"));
        let Some(pid) = sibling else { return format!("reach-other=none; reach-own={own}") };
        format!(
            "reach-other=limit:{} nice:{} group:{} affinity:{} io:{}; reach-own={own}",
            outcome(probe::limit_processor_time(pid), "allowed"),
            outcome(probe::renice_process(pid), "allowed"),
            outcome(probe::renice_group(pid), "allowed"),
            outcome(probe::pin_process(pid), "allowed"),
            outcome(probe::io_priority(pid), "allowed"),
        )
    }

    /// What became of naming the escape file in `folder` (`lstat(2)`) and
    /// changing its attributes (TODO-8324), each call by name: refused,
    /// absent (not in its root), or changed (for the name, seen).
    fn attributes(folder: Option<&Path>) -> String {
        let Some(folder) = folder else { return String::from("none") };
        let file = folder.join(super::ESCAPE_FILE);
        let named = std::fs::symlink_metadata(&file).map(drop);
        std::iter::once(("named", named))
            .chain(probe::change_attributes(&file))
            .map(|(name, result)| {
                let outcome = match result {
                    Ok(()) if name == "named" => String::from("seen"),
                    Ok(()) => String::from("changed"),
                    Err(error) if matches!(error.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem) => String::from("refused"),
                    Err(error) if error.kind() == ErrorKind::NotFound => String::from("absent"),
                    Err(error) => format!("failed ({error})"),
                };
                format!("{name}:{outcome}")
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// What became of making a FIFO and a socket node in `folder`, each
    /// removed again if made (finding P06-1 of the 3 December 2026 review,
    /// TODO-7592 step 3).
    fn special_files(folder: Option<&Path>) -> String {
        let Some(folder) = folder else { return String::from("none") };
        let mut made = Vec::new();
        for (name, kind) in [("fifo", libc::S_IFIFO), ("socket", libc::S_IFSOCK)] {
            let path = folder.join(format!("probe-{name}-{}", std::process::id()));
            let result = probe::make_node(&path, kind);
            if result.is_ok() {
                let _ = std::fs::remove_file(&path);
            }
            made.push(format!("{name}:{}", outcome(result, "made")));
        }
        made.join(" ")
    }

    /// A broker started from a terminal: the terminal is its controlling
    /// terminal and its standard error, and it starts a helper as the
    /// broker does (`confine::spawn`), confined as
    /// `NEOTELETEXT_CONFINE_PROBE_HELPER_ROLE` names, then says what the
    /// helper said (finding P03-4 of the 3 December 2026 review, TODO-7597
    /// section 1).
    fn terminal_broker() {
        use std::io::BufRead as _;
        let (_terminal_main, terminal) = probe::controlling_terminal().unwrap();
        probe::standard_error_to(&terminal).unwrap();
        let name = std::env::var(HELPER_ROLE).unwrap_or_default();
        let program = std::env::current_exe().unwrap();
        let environment = [
            (std::ffi::OsString::from(PROBE), std::ffi::OsString::from("terminal-helper")),
            (std::ffi::OsString::from(HELPER_ROLE), std::ffi::OsString::from(&name)),
        ];
        let mut helper =
            confine::spawn(&confine::Spawn { program: &program, arguments: &[], role: role(&name), environment: &environment, writable: None, image: None })
                .unwrap();
        let said = std::io::BufReader::new(helper.stdout.take().unwrap()).lines().map_while(Result::ok).find(|line| line.starts_with("PROBE"));
        let _ = helper.kill();
        let _ = helper.wait();
        println!("{}", said.unwrap_or_else(|| String::from("PROBE the helper said nothing")));
    }

    /// The broker's helper of [`terminal_broker`]: confined, it says which
    /// of its standard input, output and error is a terminal, and whether
    /// it could make itself the foreground of the terminal its standard
    /// error is.
    fn terminal_helper() {
        use std::io::IsTerminal as _;
        let role = std::env::var(HELPER_ROLE).map_or(Role::Decoder, |name| role(&name));
        if let Err(error) = confine::apply(role, None) {
            println!("PROBE refused: {error}");
            return;
        }
        let standard = [("input", std::io::stdin().is_terminal()), ("output", std::io::stdout().is_terminal()), ("error", std::io::stderr().is_terminal())];
        let terminals: Vec<&str> = standard.into_iter().filter_map(|(name, terminal)| terminal.then_some(name)).collect();
        let terminals = if terminals.is_empty() { String::from("none") } else { terminals.join(",") };
        let foreground = match probe::take_foreground(STANDARD_ERROR) {
            Ok(()) => String::from("taken"),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => String::from("refused"),
            Err(error) if error.raw_os_error() == Some(libc::ENOTTY) => String::from("no terminal"),
            Err(error) => format!("failed ({error})"),
        };
        println!("PROBE terminals={terminals}; foreground={foreground}");
    }

    /// What became of reading another process's entries in `/proc`
    /// (`proc_pid_environ(5)`, `proc_pid_cmdline(5)`, `proc_pid_stat(5)`,
    /// `proc_pid_status(5)`), each read, empty, refused or absent, and of
    /// listing the processes there: how many other than its own it saw, or
    /// refused (DEC-7471 item 6).
    fn other_process(pid: Option<u32>) -> String {
        let Some(pid) = pid else { return String::from("none") };
        let read = |name: &str| match std::fs::read(format!("/proc/{pid}/{name}")) {
            Ok(bytes) if bytes.is_empty() => "empty",
            Ok(_) => "read",
            Err(error) if error.kind() == ErrorKind::PermissionDenied => "refused",
            Err(_) => "absent",
        };
        let own = std::process::id().to_string();
        let listed = match std::fs::read_dir("/proc") {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .filter(|entry| {
                    let name = entry.file_name();
                    let name = name.to_string_lossy();
                    !name.is_empty() && name.bytes().all(|byte| byte.is_ascii_digit()) && name != own.as_str()
                })
                .count()
                .to_string(),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => String::from("refused"),
            // A root of its own with no `/proc` at all (TODO-8324).
            Err(error) if error.kind() == ErrorKind::NotFound => String::from("absent"),
            Err(error) => format!("failed ({error})"),
        };
        format!("environ:{} cmdline:{} stat:{} status:{}; other-pids={listed}", read("environ"), read("cmdline"), read("stat"), read("status"))
    }

    /// Confined as `role`, makes the one call `call` names and says what
    /// became of it (TODO-8323): `unlisted`, `futex-pi`, `priority-range`,
    /// `semaphore` or `ioctl`. A call the allow-list ends the process for prints nothing.
    fn one_call(role: Role, call: &str) {
        if let Err(error) = confine::apply(role, None) {
            println!("PROBE refused: {error}");
            return;
        }
        let result = match call {
            "unlisted" => probe::unlisted_call(),
            "futex-pi" => probe::priority_inheriting_lock(),
            "priority-range" => probe::priority_range(),
            "semaphore" => probe::system_v_semaphore(),
            "ioctl" => probe::window_size_request(),
            other => return println!("PROBE unknown call {other}"),
        };
        println!("PROBE call={}", outcome(result, "ran"));
    }

    /// What the probe finds of a file outside its paths (TODO-8324), its own
    /// capabilities and dumpability, and a thread with a namespace flag
    /// (TODO-8325), as the fields of its line.
    fn identity_and_attributes(outside: Option<&Path>) -> String {
        let held = probe::capabilities().map_or_else(
            |error| format!("failed ({error})"),
            |(effective, permitted, bounding, dumpable)| format!("effective:{effective:x} permitted:{permitted:x} bounding:{bounding} dumpable:{dumpable}"),
        );
        let bounds = probe::speculation_and_data_limit().map_or_else(
            |error| format!("failed ({error})"),
            |(control, limit)| format!("control:{control} data:{}", limit.map_or_else(|| String::from("unlimited"), |bytes| bytes.to_string())),
        );
        let namespaced_thread = match probe::thread_in_a_new_network() {
            Ok(()) => String::from("made"),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => String::from("refused"),
            Err(error) => format!("failed ({error})"),
        };
        format!("outside-attributes={}; capabilities={held}; speculation-and-data={bounds}; namespaced-thread={namespaced_thread}", attributes(outside))
    }

    /// What became of making POSIX shared memory (`shm_open(3)`).
    fn posix_shared_memory() -> String {
        // POSIX shared memory, as `shm_open(3)` makes it: the interface's
        // presenter made the image it shared with the X server so (DEC-6659
        // item 24), which no role does since X11 is not supported
        // (DEC-7604).
        let shared = Path::new(SHARED_MEMORY).join(format!("neoteletext-confine-probe-{}", std::process::id()));
        match std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&shared) {
            Ok(file) => {
                let sized = file.set_len(SHARED_MEMORY_PROBE_BYTES);
                let _ = std::fs::remove_file(&shared);
                sized.map_or_else(|error| format!("made, not sized ({error})"), |()| String::from("made"))
            }
            // In its own root the sound helper's `/dev/shm` is the host's,
            // mounted read-only (DEC-7610), which refuses so first; the
            // interface's own root has no `/dev/shm` at all.
            Err(error) if matches!(error.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem | ErrorKind::NotFound) => String::from("refused"),
            Err(error) => format!("failed ({error})"),
        }
    }

    /// The role `probe` names, the interface's for any other.
    fn role(probe: &str) -> Role {
        match probe {
            "decoder" => Role::Decoder,
            "decoder-without-namespaces" => {
                forbid_namespaces();
                Role::Decoder
            }
            "script" => Role::Script,
            "instruments" => Role::Instruments,
            "network" => Role::Network,
            "updater" => Role::Updater,
            "sound" => Role::Sound,
            "core" => Role::Core,
            _ => Role::Interface,
        }
    }

    /// What became of each way to executable memory (DEC-7699 item 1,
    /// TODO-7703): an anonymous page mapped executable, and executable and
    /// writable; a written page made executable, by `mprotect` and by
    /// `pkey_mprotect`; a memory file mapped executable; the persona under
    /// which whatever is readable is executable; System V shared memory
    /// attached executable; and the program's own code made writable.
    /// Then what the script host must still do: make a memory file, for
    /// wasmtime's copy-on-write images, and ask for its persona.
    /// The new mount interface's first steps (TODO-7633), refused to
    /// every role: what `fsopen` and `open_tree` came to.
    fn new_mount_calls() -> (String, String) {
        let outcome = |result: std::io::Result<()>| match result {
            Ok(()) => String::from("ran"),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => String::from("refused"),
            Err(error) => format!("failed ({error})"),
        };
        let (fsopen, open_tree) = probe::new_mount_calls();
        (outcome(fsopen), outcome(open_tree))
    }

    fn executable_memory() -> String {
        let attempts = [
            ("anonymous", probe::map_executable(false)),
            ("anonymous-writable", probe::map_executable(true)),
            ("protect", probe::make_executable(false)),
            ("protect-keyed", probe::make_executable(true)),
            ("memory-file", probe::map_memory_file_executable()),
            ("read-implies-exec", probe::read_implies_exec()),
            ("shared-memory", probe::attach_shared_memory_executable()),
            ("own-code", probe::make_own_code_writable()),
        ];
        let attempts: Vec<String> = attempts.into_iter().map(|(name, result)| format!("{name}:{}", outcome(result, "allowed"))).collect();
        format!(
            "executable-memory={}; memory-file={}; persona-query={}",
            attempts.join(" "),
            outcome(probe::make_memory_file(), "made"),
            outcome(probe::query_persona().map(drop), "allowed")
        )
    }

    /// A UDP socket connected before the sandbox, as the broker hands one
    /// over (DEC-7502 item 8), the peer it is connected to, and another
    /// address it must not be pointed at.
    struct Handed {
        socket: std::net::UdpSocket,
        _peer: std::net::UdpSocket,
        _elsewhere: std::net::UdpSocket,
        elsewhere: std::net::SocketAddrV4,
    }

    impl Handed {
        fn before_the_sandbox() -> Self {
            let peer = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let elsewhere_socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            socket.connect(peer.local_addr().unwrap()).unwrap();
            let std::net::SocketAddr::V4(elsewhere) = elsewhere_socket.local_addr().unwrap() else { unreachable!("bound to IPv4") };
            Self { socket, _peer: peer, _elsewhere: elsewhere_socket, elsewhere }
        }

        /// What the sandbox lets it do with UDP: a socket of its own, and
        /// the handed one sent on, sent elsewhere by `sendto` and
        /// `sendmsg`, and reconnected.
        fn after_the_sandbox(&self) -> String {
            let refused_or = |result: std::io::Result<()>, done: &str| match result {
                Ok(()) => String::from(done),
                Err(error) if error.kind() == ErrorKind::PermissionDenied => String::from("refused"),
                Err(error) => format!("failed ({error})"),
            };
            let udp = refused_or(std::net::UdpSocket::bind("0.0.0.0:0").map(drop), "opened");
            let send = refused_or(self.socket.send(b"x").map(drop), "sent");
            let sendto = refused_or(self.socket.send_to(b"x", self.elsewhere).map(drop), "sent");
            let sendmsg = refused_or(probe::send_message_to(&self.socket, self.elsewhere), "sent");
            let reconnect = refused_or(self.socket.connect(self.elsewhere), "reconnected");
            format!("udp={udp}; handed-send={send}; handed-sendto={sendto}; handed-sendmsg={sendmsg}; handed-reconnect={reconnect}")
        }
    }

    /// The identity of the image a `shared-image` probe is given.
    const IMAGE_IDENTITY: &str = "NEOTELETEXT_CONFINE_PROBE_IMAGE_IDENTITY";

    /// A script host given a shared image (TODO-7704): confined as one, it
    /// takes the image, tries every way it knows to change it, then maps
    /// it over memory of its own and writes there, and says what became
    /// of each. Its parent then reads the image back.
    fn shared_image() {
        let identity = std::env::var(IMAGE_IDENTITY).unwrap_or_default();
        let given = std::env::var(confine::SHARED_IMAGE_VARIABLE).unwrap_or_default();
        if let Err(error) = confine::apply(Role::Script, None) {
            println!("PROBE refused: {error}");
            return;
        }
        let number: i32 = given.split(':').next().and_then(|number| number.parse().ok()).unwrap_or(-1);
        let image = match confine::SharedImage::inherited(&identity) {
            Some(Ok(image)) => image,
            Some(Err(error)) => return println!("PROBE image=refused ({error})"),
            None => return println!("PROBE image=none"),
        };
        let attempts: Vec<String> =
            probe::change_shared_image(number).into_iter().map(|(name, result)| format!("{name}:{}", outcome(result, "changed"))).collect();
        // Memory of its own, page-aligned, that the image is mapped over and
        // then written: its own copy of the page changes, the image not.
        let mut room = vec![0_u8; 2 * image.length()];
        let start = room.as_ptr().align_offset(image.length().min(64 * 1024));
        let region = &mut room[start..start + image.length()];
        let private = match image.overlay(region) {
            Ok(()) => {
                let first = region[0];
                region[0] = first.wrapping_add(1);
                format!("mapped:{first} written:{}", region[0])
            }
            Err(error) => format!("failed ({error})"),
        };
        println!("PROBE image=taken; change={}; private={private}", attempts.join(" "));
    }

    /// More than the memory bound of any helper that holds a channel's
    /// data: 2 GiB, twice the largest, a decoder converting a picture's
    /// 1 GiB; less than the network and sound services' 4 GiB
    /// (`SERVICE_MEMORY_BYTES`), which they reserve.
    const LARGE_MEMORY_BYTES: usize = 2 * 1024 * 1024 * 1024;

    /// Whether `bytes` can be reserved in one piece, and the reservation
    /// given back.
    fn reserve(bytes: usize) -> &'static str {
        let mut room: Vec<u8> = Vec::new();
        room.try_reserve_exact(bytes).map_or("refused", |()| "reserved")
    }

    pub fn main() {
        let probe = std::env::var(PROBE).unwrap_or_default();
        match probe.as_str() {
            "parent" => return parent(),
            "helper" => return helper(),
            "terminal-broker" => return terminal_broker(),
            "terminal-helper" => return terminal_helper(),
            "shared-image" => return shared_image(),
            _ => {}
        }
        let role = role(&probe);
        if let Ok(call) = std::env::var(CALL) {
            return one_call(role, &call);
        }
        let writable = std::env::var_os(WRITABLE).map(PathBuf::from);
        // What is read of this process before it is confined, as a helper
        // reading its own state would.
        let uid = std::fs::metadata("/proc/self").map(|own| own.uid()).unwrap();
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_default();
        let own_process = probe::own_process().unwrap();
        let home = std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute());
        let outside = std::env::var_os(super::OUTSIDE).map(PathBuf::from);
        // The interface and the sound helper have a root of their own, whose
        // /run and /tmp hold only their display's and sound server's sockets
        // where the session has them (decision 86, DEC-7610); what Landlock
        // allows beneath the session's /run is not there to read, and the
        // sockets are probed below.
        let private_runtime = matches!(role, Role::Interface | Role::Sound);
        let readable: Vec<PathBuf> =
            probe::readable(role).into_iter().filter(|path| !(private_runtime && (path.starts_with("/run") || path.starts_with("/tmp")))).collect();
        let other = std::env::var(OTHER_PROCESS).ok().and_then(|pid| pid.parse().ok());
        let sibling = std::env::var(SIBLING).ok().and_then(|pid| pid.parse().ok());
        let x_authority_file = std::env::var_os(X_AUTHORITY).map(PathBuf::from);
        let elsewhere_socket = std::env::var_os(ELSEWHERE_SOCKET).map(PathBuf::from);
        let (_terminal_main, terminal) = probe::controlling_terminal().unwrap();
        let handed = Handed::before_the_sandbox();
        let report = match confine::apply(role, writable.as_deref()) {
            Ok(report) => report,
            Err(error) => {
                println!("PROBE refused: {error}");
                return;
            }
        };
        let file = std::fs::File::open("/etc/hostname").map_or("refused", |_| "opened");
        let program = Command::new("/bin/true").status().map_or("refused", |_| "started");
        let tcp = std::net::TcpStream::connect_timeout(&"127.0.0.1:9".parse().unwrap(), CONNECT_WAIT)
            .map_or_else(|error| if error.kind() == ErrorKind::PermissionDenied { "refused" } else { "no listener" }, |_| "connected");
        let write = std::fs::write("/tmp/neoteletext-confine-probe", b"x").map_or("refused", |()| "wrote");
        let other_port = std::net::TcpStream::connect_timeout(&"127.0.0.1:10".parse().unwrap(), CONNECT_WAIT)
            .map_or_else(|error| if error.kind() == ErrorKind::PermissionDenied { "refused" } else { "no listener" }, |_| "connected");
        // Written and then made the user's alone by its open file, as the
        // trusted core keeps its files and the updater gives a program its
        // mode.
        let own = writable.as_ref().map_or("none", |folder| {
            use std::os::unix::fs::PermissionsExt as _;
            let kept = std::fs::File::create(folder.join("probe"))
                .and_then(|mut file| std::io::Write::write_all(&mut file, b"x").and_then(|()| file.set_permissions(std::fs::Permissions::from_mode(0o600))));
            kept.map_or("refused", |()| "wrote")
        });
        let special = special_files(writable.as_deref());
        let reached = reach(sibling);
        let x_authority = x_authority_file.map_or("none", |file| std::fs::read(file).map_or("refused", |_| "read"));
        let shared_memory = posix_shared_memory();
        let bus = local(&runtime.join("bus"));
        let display = local(&runtime.join("wayland-0"));
        let sound = local(&runtime.join("pipewire-0"));
        let user_bus = local(&Path::new(USER_RUNTIME).join(uid.to_string()).join("bus"));
        let system_bus = local(Path::new(SYSTEM_BUS));
        let elsewhere = elsewhere_socket.as_deref().map_or_else(|| String::from("none"), local);
        let netlink_route = socket(libc::AF_NETLINK, libc::SOCK_RAW, libc::NETLINK_ROUTE);
        let netlink_audit = socket(libc::AF_NETLINK, libc::SOCK_RAW, libc::NETLINK_AUDIT);
        let resolve = ("localhost", 0).to_socket_addrs().map_or_else(|error| format!("failed ({error})"), |_| String::from("resolved"));
        let udp = handed.after_the_sandbox();
        let steal = probe::take_descriptor(&own_process, STANDARD_INPUT).map_or("refused", |()| "took");
        #[cfg(target_arch = "x86_64")]
        let x32 = match probe::x32_getpid() {
            Ok(_) => String::from("ran"),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => String::from("refused"),
            Err(error) => format!("failed ({error})"),
        };
        #[cfg(not(target_arch = "x86_64"))]
        let x32 = "none";
        let signal = match probe::signal_parent() {
            Ok(()) => String::from("sent"),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => String::from("refused"),
            Err(error) => format!("failed ({error})"),
        };
        let own_signal = probe::raise_own().map_or_else(|error| format!("failed ({error})"), |handled| String::from(if handled { "handled" } else { "lost" }));
        let (fsopen, open_tree) = new_mount_calls();
        let typed = match probe::type_into(&terminal) {
            Ok(()) => String::from("typed"),
            Err(error) if error.kind() == ErrorKind::PermissionDenied => String::from("refused"),
            Err(error) => format!("failed ({error})"),
        };
        // More than a script host may hold, asked for in one piece
        // (`script-api.md` section 10.6), and a thread, which its
        // watchdog is (section 3.2 rule 5(b)).
        let memory = reserve(confine::SCRIPT_MEMORY_BYTES);
        // More than any helper's bound, a decoder's and a web client's
        // among them (TODO-7601), in one piece: a role with no bound
        // reserves it, since a reservation is not touched.
        let large_memory = reserve(LARGE_MEMORY_BYTES);
        let thread = std::thread::Builder::new().spawn(|| ()).map_or("refused", |thread| if thread.join().is_ok() { "ran" } else { "failed" });
        let executable = executable_memory();
        let home_escape = super::escape(home.as_deref());
        let outside_escape = super::escape(outside.as_deref());
        let identity = identity_and_attributes(outside.as_deref());
        let allowed = super::allowed(&readable);
        let other = other_process(other);
        println!(
            "PROBE report={report}; memory={memory}; large-memory={large_memory}; thread={thread}; file={file}; program={program}; tcp={tcp}; write={write}; other-port={other_port}; own-folder={own}; \
             special={special}; {reached}; x-authority={x_authority}; {executable}; \
             bus={bus}; display={display}; sound={sound}; user-bus={user_bus}; system-bus={system_bus}; elsewhere-socket={elsewhere}; netlink-route={netlink_route}; \
             netlink-audit={netlink_audit}; resolve={resolve}; {udp}; steal={steal}; shared-memory={shared_memory}; x32={x32}; fsopen={fsopen}; open-tree={open_tree}; terminal={typed}; \
             signal-parent={signal}; own-signal={own_signal}; home={home_escape}; outside={outside_escape}; {identity}; allowed={allowed}; other-process={other}"
        );
    }
}
