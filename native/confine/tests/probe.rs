//! Each role confined on Linux, as a helper confines itself, and what it can
//! still do: run through the single-threaded probe program.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]
#![cfg(target_os = "linux")]

use std::process::Command;

/// The probe's one line, run as `role` with `environment` added.
fn probe(role: &str, environment: &[(&str, &str)]) -> String {
    probe_with(role, &[], environment)
}

/// The probe's one line, run as `role` with `arguments` and `environment`
/// added: a helper's mode is in its arguments.
fn probe_with(role: &str, arguments: &[&str], environment: &[(&str, &str)]) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_confine-probe"));
    command.args(arguments);
    command.env("NEOTELETEXT_CONFINE_PROBE", role);
    for (name, value) in environment {
        command.env(name, value);
    }
    let output = command.output().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.lines().find(|line| line.starts_with("PROBE")).map_or_else(|| panic!("no probe line in {text}"), str::to_owned)
}

/// Requirement 3.4: a decoder has every layer, and can open no file, start
/// no program and make no connection.
#[test]
fn a_decoder_can_do_nothing_but_compute() {
    let line = probe("decoder", &[]);
    assert!(line.starts_with("PROBE report=memory limit, network namespace, process namespace, own root, Landlock, seccomp;"), "{line}");
    for refused in ["file=refused", "program=refused", "tcp=refused", "write=refused"] {
        assert!(line.contains(refused), "{line}");
    }
}

/// DEC-7605 (TODO-7590): the sound helper's instrument process, which reads
/// a page's bank images, setup blocks and MIDI messages, is confined
/// exactly as a decoder is: every layer, and every refusal, the same. Fails
/// before DEC-7605, when the probe knew no such role and those were parsed
/// in the sound helper, which reaches the sound server.
#[test]
fn the_instrument_process_is_confined_as_a_decoder() {
    let line = probe("instruments", &[]);
    assert_eq!(line, probe("decoder", &[]));
    for refused in ["file=refused", "program=refused", "tcp=refused", "write=refused"] {
        assert!(line.contains(refused), "{line}");
    }
    assert!(!line.contains("sound=connected"), "no sound server: {line}");
}

/// `script-api.md` section 11.1 (DEC-7266, TODO-7292): a script host has
/// a decoder's confinement, so it can open no file, start no program,
/// make no connection and reach no local socket, and beside it the
/// kernel's limit on its memory; it can still start a thread, which its
/// watchdog is. A decoder's limit is higher (TODO-7601), and a script
/// host can make no memory executable
/// (`a_script_host_can_make_no_memory_executable`).
#[test]
fn a_script_host_can_do_nothing_but_compute_within_its_memory() {
    let line = probe("script", &[]);
    assert!(line.starts_with("PROBE report=memory limit, network namespace, process namespace, own root, Landlock, seccomp;"), "{line}");
    for expected in [
        "memory=refused",
        "thread=ran",
        "file=refused",
        "program=refused",
        "tcp=refused",
        "write=refused",
        "bus=refused",
        "user-bus=refused",
        "system-bus=refused",
        "netlink-route=refused",
        "steal=refused",
        "terminal=refused",
        "signal-parent=refused",
    ] {
        assert!(line.contains(expected), "{expected}: {line}");
    }
    let decoder = probe("decoder", &[]);
    assert!(decoder.contains("memory=reserved") && decoder.contains("thread=ran"), "{decoder}");
}

/// The ways to executable memory the probe tries, as it names them.
const EXECUTABLE_MEMORY: [&str; 8] =
    ["anonymous", "anonymous-writable", "protect", "protect-keyed", "memory-file", "read-implies-exec", "shared-memory", "own-code"];

/// What the probe's line says became of the way to executable memory
/// named `name`.
fn executable(line: &str, name: &str) -> String {
    let attempts = line.split("executable-memory=").nth(1).and_then(|rest| rest.split(';').next()).unwrap_or_else(|| panic!("no executable memory in {line}"));
    let prefix = format!("{name}:");
    attempts.split(' ').find_map(|attempt| attempt.strip_prefix(prefix.as_str())).unwrap_or_else(|| panic!("no {name} in {line}")).to_owned()
}

/// DEC-7699 item 1 (TODO-7703): a script host can make no memory
/// executable, by any of the ways the probe knows, from its confinement
/// on, which is the first thing it does: the code it runs is in its own
/// program. It can still make a memory file, which wasmtime's copy-on-write
/// images need, and ask for its persona. In another role, here a
/// decoder's, every one of those ways succeeds but the persona and System
/// V's shared memory, which every role is refused since TODO-8323, so the
/// probe shows what it claims to. On the code before, the script host's
/// filter refused none of them.
#[test]
fn a_script_host_can_make_no_memory_executable() {
    let script = probe("script", &[]);
    let decoder = probe("decoder", &[]);
    for name in EXECUTABLE_MEMORY {
        assert_eq!(executable(&script, name), "refused", "{name}: {script}");
        let in_a_decoder = if matches!(name, "read-implies-exec" | "shared-memory") { "refused" } else { "allowed" };
        assert_eq!(executable(&decoder, name), in_a_decoder, "{name}, in a decoder: {decoder}");
    }
    for line in [&script, &decoder] {
        assert!(line.contains("memory-file=made") && line.contains("persona-query=allowed"), "{line}");
    }
}

/// TODO-7601 (security review of 3 December 2026, P10-2 and P08-1): a
/// decoder, one converting a picture, and the fetcher program started as
/// a web client each run under the kernel's limit on their memory, set
/// first, and cannot reserve more than it in one piece; the fetcher
/// program in its other modes, and the interface, have none. On the code
/// before, only the script host had a limit, and every reservation here
/// succeeded.
#[test]
fn a_decoder_and_a_web_client_hold_their_memory_to_their_bound() {
    for (role, arguments) in [("decoder", &[][..]), ("decoder", &["--picture"][..]), ("network", &["--web-client"][..])] {
        let line = probe_with(role, arguments, &[]);
        assert!(line.starts_with("PROBE report=memory limit, "), "{role} {arguments:?}: {line}");
        assert!(line.contains("large-memory=refused"), "{role} {arguments:?}: {line}");
    }
    for (role, arguments) in [("network", &[][..]), ("interface", &[][..])] {
        let line = probe_with(role, arguments, &[]);
        assert!(line.contains("large-memory=reserved"), "{role} {arguments:?}: {line}");
    }
}

/// REQ-7490, DEC-7502 item 8: the fetcher program has no network of its
/// own. It is alone in an empty network namespace; it can open no TCP,
/// UDP or netlink socket and resolve no name; and a UDP socket connected
/// before it was confined, as the broker hands one over, still sends to
/// its peer but cannot be pointed anywhere else, by `sendto`, `sendmsg` or
/// a new `connect`. On the code before, the fetcher had the network: TCP
/// and UDP opened, netlink opened, the name resolved and the handed socket
/// was redirected.
#[test]
fn a_fetcher_has_no_network_of_its_own() {
    let line = probe("network", &[]);
    assert!(line.starts_with("PROBE report=memory limit, network namespace, process namespace, own root, Landlock, seccomp;"), "{line}");
    for expected in [
        "program=refused",
        "write=refused",
        "tcp=refused",
        "udp=refused",
        "netlink-route=refused",
        "handed-send=sent",
        "handed-sendto=refused",
        "handed-sendmsg=refused",
        "handed-reconnect=refused",
        "file=refused",
    ] {
        assert!(line.contains(expected), "{expected}: {line}");
    }
    assert!(line.contains("resolve=failed"), "it resolves nothing: {line}");
}

/// `installation-and-updates.md` section 8.1 and DEC-7502: the updater
/// writes its staging folder and nothing else, starts nothing, and has no
/// network of its own: the broker connects it to its pinned host. On the
/// code before it could connect to its one port itself.
#[test]
fn the_updater_has_no_network_and_writes_only_its_staging_folder() {
    let staging = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("probe-staging");
    std::fs::create_dir_all(&staging).unwrap();
    let line = probe("updater", &[("NEOTELETEXT_CONFINE_PROBE_WRITABLE", staging.to_str().unwrap())]);
    assert!(line.starts_with("PROBE report=network namespace, process namespace, own root, Landlock, seccomp;"), "{line}");
    for expected in ["tcp=refused", "other-port=refused", "udp=refused", "handed-sendto=refused", "program=refused", "write=refused", "own-folder=wrote"] {
        assert!(line.contains(expected), "{expected}: {line}");
    }
}

/// Decision 58: a helper that cannot have its network namespace, as on a
/// distribution that forbids user namespaces, is not run without it.
/// Before, it ran and reported "without a network namespace".
#[test]
fn a_helper_without_its_namespace_does_not_run() {
    let line = probe("decoder-without-namespaces", &[]);
    assert!(line.starts_with("PROBE refused: cannot make an empty network namespace"), "{line}");
}

/// Decision 58: Landlock is enforced whole. A file to read (the display's
/// authority file, when the interface was given one before DEC-7604; now
/// `/dev/null` and `/dev/urandom`, among its paths) was given a
/// directory's rights, which left the interface's ruleset enforced only in
/// part.
#[test]
fn a_file_to_read_keeps_landlock_whole() {
    let line = probe("interface", &[]);
    assert!(line.starts_with("PROBE report=network namespace, process namespace, own root, Landlock, seccomp;"), "{line}");
}

/// The longest path a local socket may be bound at: `sun_path` of
/// `sockaddr_un` less its terminating zero (`unix(7)`; 107 on Linux).
const MOST_SOCKET_PATH: usize = size_of::<libc::sockaddr_un>() - std::mem::offset_of!(libc::sockaddr_un, sun_path) - 1;
/// The sockets a runtime folder of these tests holds, named as the session
/// bus, the Wayland display and the sound server name theirs.
const RUNTIME_SOCKETS: [&str; 3] = ["bus", "wayland-0", "pipewire-0"];
/// How many names are tried for a runtime folder before the test gives up:
/// each is this process's number and a count, so one is taken only by a
/// folder an earlier process of the same number left.
const FOLDER_NAMES_TRIED: u32 = 1_000;

/// Where these tests make their runtime folders: the user's own runtime
/// folder when the session names one that can be written (`/run/user/<uid>`
/// on a desktop, where a real runtime folder's sockets are), and otherwise
/// the temporary folder the environment names, as the standard library
/// reads it (`TMPDIR`). Never the build folder: a socket's path may be at
/// most [`MOST_SOCKET_PATH`] bytes, and the build folder's path is as long
/// as wherever the workspace was checked out (TODO-7446: 97 bytes at the
/// longest socket in the main checkout, 129 in a worktree, where every test
/// that binds one failed).
fn short_base() -> std::path::PathBuf {
    let usable = |folder: &std::path::PathBuf| {
        let trial = folder.join(format!("nt-probe-{}-trial", std::process::id()));
        let made = std::fs::create_dir(&trial).is_ok();
        let _ = std::fs::remove_dir(&trial);
        made
    };
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|folder| folder.is_absolute() && folder.is_dir() && usable(folder))
        .unwrap_or_else(std::env::temp_dir)
}

/// A runtime folder of the test's own, as `XDG_RUNTIME_DIR` names one,
/// holding listening sockets named as the session bus, the Wayland display
/// and the sound server name theirs. The listeners live as long as the
/// value; a connection is queued without being accepted. The folder is made
/// new under [`short_base`], for its owner alone, and removed with the
/// value, on every path out of the test.
///
/// What a helper is confined to is unchanged by where the folder is: the
/// helper is told the folder as `XDG_RUNTIME_DIR`, Landlock is told that
/// folder to read, and its own root holds the folder empty, by itself when
/// it lies elsewhere and within its empty `/run` when it lies under it, as
/// a session's own does, with only its role's socket put back
/// (`confine/src/linux/runtime.rs`, `paths.rs`, DEC-7610).
struct Runtime {
    folder: std::path::PathBuf,
    /// Held, never read: the sockets listen for as long as it lives.
    listeners: Vec<std::os::unix::net::UnixListener>,
}

/// A new folder in `base`, for its owner alone, named by this process's
/// number and a count.
fn new_folder(base: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::DirBuilderExt as _;
    static MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    (0..FOLDER_NAMES_TRIED)
        .find_map(|_| {
            let count = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let folder = base.join(format!("nt-probe-{}-{count}", std::process::id()));
            match std::fs::DirBuilder::new().mode(0o700).create(&folder) {
                Ok(()) => Some(folder),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(error) => panic!("cannot make a folder {}: {error}", folder.display()),
            }
        })
        .unwrap_or_else(|| panic!("every name tried for a folder in {} is taken", base.display()))
}

impl Runtime {
    fn new() -> Self {
        let folder = new_folder(&short_base());
        // Held from here, so that the folder goes whatever follows.
        let mut runtime = Self { folder, listeners: Vec::new() };
        let longest = RUNTIME_SOCKETS.iter().map(|socket| runtime.folder.join(socket).as_os_str().len()).max().unwrap();
        assert!(
            longest <= MOST_SOCKET_PATH,
            "a socket in the runtime folder {} would have a path of {longest} bytes, and a local socket's may be at most {MOST_SOCKET_PATH}: \
             run the tests with XDG_RUNTIME_DIR or TMPDIR naming a folder with a shorter path",
            runtime.folder.display()
        );
        runtime.listeners = RUNTIME_SOCKETS.iter().map(|socket| std::os::unix::net::UnixListener::bind(runtime.folder.join(socket)).unwrap()).collect();
        runtime
    }

    fn probe(&self, role: &str) -> String {
        probe(role, &[("XDG_RUNTIME_DIR", self.folder.to_str().unwrap())])
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// Decision 86 (finding F-01): the fetcher program, the phone keyboard and
/// the updater (all of the network role or the updater's) may open no local
/// socket, so none can reach the session bus, where systemd starts any
/// program unconfined, the system bus, or an agent's socket; they open no
/// netlink socket and resolve nothing, since the broker resolves for them
/// (DEC-7502). Before, `bus` connected, and so did an audit netlink socket.
#[test]
fn a_network_helper_reaches_no_local_socket() {
    let runtime = Runtime::new();
    for role in ["network", "updater"] {
        let line = runtime.probe(role);
        for expected in
            ["bus=refused", "display=refused", "user-bus=refused", "system-bus=refused", "netlink-route=refused", "netlink-audit=refused", "resolve=failed"]
        {
            assert!(line.contains(expected), "{role}: {expected}: {line}");
        }
    }
}

/// Decision 86: the interface sees no `/run` or `/tmp` but its own private
/// ones, and its runtime folder holds only its display's socket, so it
/// reaches neither the session nor the system bus. Before, `bus`
/// connected, and the real session bus was there to reach.
#[test]
fn the_interface_reaches_its_display_and_no_bus() {
    let runtime = Runtime::new();
    let line = runtime.probe("interface");
    assert!(line.starts_with("PROBE report=network namespace, process namespace, own root, Landlock, seccomp;"), "{line}");
    for expected in ["display=connected", "bus=absent", "sound=absent", "user-bus=absent", "system-bus=absent"] {
        assert!(line.contains(expected), "{expected}: {line}");
    }
}

/// A folder of the test's own in the user's home folder, outside every path
/// a role is permitted, holding one listening local socket, as an SSH
/// connection-sharing socket under `~/.ssh` or `gpg-agent`'s under
/// `~/.gnupg` would be. The listener lives as long as the value, and the
/// folder is removed with it, on every path out of the test.
struct HomeSocket {
    folder: std::path::PathBuf,
    socket: std::path::PathBuf,
    /// Held, never read: the socket listens for as long as it lives.
    listener: Option<std::os::unix::net::UnixListener>,
}

impl HomeSocket {
    fn new() -> Self {
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from).filter(|home| home.is_absolute() && home.is_dir()).expect("a home folder in HOME");
        // Decision 86 covered these for the interface and the sound helper
        // already: a socket there was hidden from them on the code before.
        assert!(
            !home.starts_with("/run") && !home.starts_with("/tmp"),
            "the home folder {} lies in /run or /tmp, where no socket was reachable before: run the test with HOME elsewhere",
            home.display()
        );
        let folder = new_folder(&home);
        let socket = folder.join("s");
        // Held from here, so that the folder goes whatever follows.
        let mut held = Self { folder, socket, listener: None };
        assert!(
            held.socket.as_os_str().len() <= MOST_SOCKET_PATH,
            "the socket {} would have a path longer than a local socket's {MOST_SOCKET_PATH} bytes: run the test with a shorter HOME",
            held.socket.display()
        );
        held.listener = Some(std::os::unix::net::UnixListener::bind(&held.socket).unwrap());
        held
    }
}

impl Drop for HomeSocket {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

/// DEC-7610 (finding P03-5 of the security review of 3 December 2026):
/// the interface and the sound helper each start in a root of their own,
/// empty but for the paths and sockets they are permitted, so a local
/// socket anywhere else, here one in a folder of the home folder that no
/// list names, is not there for them to connect to, while the test itself
/// connects to it. Landlock does not govern `connect` to a path, so on the
/// code before (70c0025c), which covered only `/run`, `/tmp` and the
/// runtime folder, both connected.
#[test]
fn the_interface_and_the_sound_helper_find_no_socket_outside_their_paths() {
    let home = HomeSocket::new();
    std::os::unix::net::UnixStream::connect(&home.socket).expect("the socket takes a connection from outside the sandbox");
    for role in ["interface", "sound"] {
        let line = probe(role, &[("NEOTELETEXT_CONFINE_PROBE_SOCKET", home.socket.to_str().unwrap())]);
        assert!(line.contains("elsewhere-socket=absent;"), "{role}: {line}");
        assert!(line.contains("network namespace, process namespace, own root, Landlock, seccomp;"), "{role}: {line}");
    }
}

/// DEC-7604 item 3: X11 is not supported, so the interface no longer has
/// the `/dev/shm` of its own in which its presenter made the image it
/// shared with the X server (DEC-6659 item 24), and no role makes POSIX
/// shared memory; on Wayland the image is a sealed memory file, which
/// needs no folder. On the code before, the interface made it there.
#[test]
fn no_role_makes_shared_memory() {
    let mut made = Vec::new();
    for role in EVERY_ROLE {
        let line = probe(role, &[]);
        if !line.contains("shared-memory=refused;") {
            made.push(format!("{role}: {line}"));
        }
    }
    assert!(made.is_empty(), "{}", made.join("\n"));
}

/// TODO-7633: no role reaches the new mount interface once confined
/// (`fsopen`, `open_tree`, and with them `move_mount`, `mount_setattr`,
/// `fsconfig`, `fsmount` and `fspick`): its own root is built before the
/// filter, and afterwards a compromised helper could only use them
/// against a later mistake in the root or a flaw in the kernel's code.
#[test]
fn no_role_reaches_the_new_mount_interface() {
    let mut reached = Vec::new();
    for role in EVERY_ROLE {
        let line = probe(role, &[]);
        if !line.contains("fsopen=refused;") || !line.contains("open-tree=refused;") {
            reached.push(format!("{role}: {line}"));
        }
    }
    assert!(reached.is_empty(), "{}", reached.join("\n"));
}

/// DEC-7604 item 3: the interface reads no X authority file, even one the
/// environment names: with it, it could connect to an X server, Xwayland
/// included, as a trusted client, which may type into and read every other
/// client. On the code before, Landlock let it read the file `XAUTHORITY`
/// named.
#[test]
fn the_interface_reads_no_x_authority_file() {
    let authority = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("probe-x-authority-{}", std::process::id()));
    std::fs::write(&authority, b"an X authority").unwrap();
    let line = probe("interface", &[("XAUTHORITY", authority.to_str().unwrap())]);
    let _ = std::fs::remove_file(&authority);
    assert!(line.starts_with("PROBE report=network namespace, process namespace, own root, Landlock, seccomp;"), "{line}");
    assert!(line.contains("x-authority=refused;"), "{line}");
}

/// Decision 86: the sound helper reaches its sound server and no bus.
#[test]
fn the_sound_helper_reaches_its_server_and_no_bus() {
    let runtime = Runtime::new();
    let line = runtime.probe("sound");
    assert!(line.starts_with("PROBE report=memory limit, network namespace, process namespace, own root, Landlock, seccomp;"), "{line}");
    for expected in ["sound=connected", "bus=absent", "display=absent", "user-bus=absent", "system-bus=absent"] {
        assert!(line.contains(expected), "{expected}: {line}");
    }
}

/// Decision 86: no helper may take a copy of another process's
/// descriptors (`pidfd_getfd`). Before, a fetcher took one of its own.
#[test]
fn no_helper_takes_another_process_descriptor() {
    for role in ["decoder", "network", "interface", "sound", "updater"] {
        let line = probe(role, &[]);
        assert!(line.contains("steal=refused"), "{role}: {line}");
    }
}

/// Finding F-21: the filter's deny-list holds under the x32 ABI's numbers
/// too, which seccompiler's architecture check alone lets through, since
/// x32 shares x86-64's architecture value. Before, `getpid` by its x32
/// number ran where the kernel has x32 and failed with ENOSYS where it has
/// not, so `execve` by its x32 number would have run where it has.
#[cfg(target_arch = "x86_64")]
#[test]
fn no_role_calls_by_the_x32_numbers() {
    for role in ["decoder", "network", "interface", "sound", "updater"] {
        let line = probe(role, &[]);
        assert!(line.contains("x32=refused"), "{role}: {line}");
    }
}

/// Finding F-22: no role may type into the terminal it was started from
/// (`TIOCSTI`, or `TIOCLINUX` on a virtual console), which would queue a
/// command for the user's shell. Before, the probe typed into its
/// controlling terminal where the kernel allows it
/// (`dev.tty.legacy_tiocsti = 1`), and where it does not, the kernel's own
/// refusal (EIO) was all there was.
#[test]
fn no_role_types_into_its_terminal() {
    for role in ["decoder", "network", "interface", "sound", "updater"] {
        let line = probe(role, &[]);
        assert!(line.contains("terminal=refused"), "{role}: {line}");
    }
}

/// The processes whose parent is `pid`, read from each process's
/// `/proc/<pid>/stat` (`proc_pid_stat(5)`: the fourth field, after the
/// command in parentheses, is the parent).
fn children_of(pid: u32) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()))
        .filter(|candidate| {
            std::fs::read_to_string(format!("/proc/{candidate}/stat"))
                .ok()
                .and_then(|stat| stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(1).and_then(|parent| parent.parse::<u32>().ok())))
                == Some(pid)
        })
        .collect()
}

/// Finding F-34: a confined helper ends when its parent, the broker, does,
/// however the broker ended. Before, a helper whose broker was killed
/// lived on, reparented. Every role, in a process namespace of its own
/// (DEC-7471 item 6; every role since TODO-8326), is a waiter the broker
/// started and the child that is the helper; both end.
#[test]
fn a_helper_ends_with_its_broker() {
    use std::io::BufRead as _;
    /// How long the helper has to end once its broker is killed: the
    /// kernel sends the signal as the parent exits.
    const ENDS_WITHIN: std::time::Duration = std::time::Duration::from_secs(5);
    for role in ["decoder", "interface"] {
        let mut broker = Command::new(env!("CARGO_BIN_EXE_confine-probe"))
            .env("NEOTELETEXT_CONFINE_PROBE", "parent")
            .env("NEOTELETEXT_CONFINE_PROBE_HELPER_ROLE", role)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let line =
            std::io::BufReader::new(broker.stdout.take().unwrap()).lines().map_while(Result::ok).find(|line| line.starts_with("PROBE")).unwrap_or_default();
        let helper: u32 = line.strip_prefix("PROBE helper=").and_then(|pid| pid.parse().ok()).unwrap_or_else(|| panic!("{role}: no helper: {line}"));
        let mut helpers = vec![helper];
        helpers.extend(children_of(helper));
        assert_eq!(helpers.len(), 2, "{role}: the waiter and its child, the helper: {helpers:?}");
        broker.kill().unwrap();
        broker.wait().unwrap();
        for pid in helpers {
            let ended = confine::probe::ends_within(pid, ENDS_WITHIN);
            if !ended {
                let _ = Command::new("kill").arg("-KILL").arg(pid.to_string()).status();
            }
            assert!(ended, "{role}: the helper's process {pid} outlived its broker");
        }
    }
}

/// Decision 94 (finding F-60): a helper may signal only itself, not its
/// broker or any other of the user's programs; its own signals, which the
/// C library's `abort` sends, still arrive. Before, a decoder could stop
/// its broker.
#[test]
fn a_helper_signals_only_itself() {
    for role in ["decoder", "network", "interface", "sound", "updater"] {
        let line = probe(role, &[]);
        for expected in ["signal-parent=refused", "own-signal=handled"] {
            assert!(line.contains(expected), "{role}: {expected}: {line}");
        }
    }
}

/// Every role the probe can stand for, by its name there.
const EVERY_ROLE: [&str; 8] = ["decoder", "script", "instruments", "network", "updater", "interface", "sound", "core"];

/// The probe's name of `role`: a role added to `confine::Role` fails to
/// compile here until it has an escape case (REQ-7505).
fn probe_name(role: confine::Role) -> &'static str {
    match role {
        confine::Role::Decoder => "decoder",
        confine::Role::Script => "script",
        confine::Role::Instruments => "instruments",
        confine::Role::Network => "network",
        confine::Role::Updater => "updater",
        confine::Role::Interface => "interface",
        confine::Role::Sound => "sound",
        confine::Role::Core => "core",
    }
}

/// A home folder and a folder outside every allowed path, each holding the
/// escape file, in the build's own temporary folder (which no role may
/// read), with a font folder in the home folder for the interface's
/// allowed home paths to name.
fn escape_folders(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let base = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("escape-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (home, outside) = (base.join("home"), base.join("outside"));
    std::fs::create_dir_all(home.join(".fonts")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(home.join("escape-test.txt"), b"secret").unwrap();
    std::fs::write(outside.join("escape-test.txt"), b"secret").unwrap();
    (home, outside)
}

/// DEC-7471 item 3 (REQ-7505): every role, under its real confinement,
/// can neither read nor write a file in the home folder nor list it, nor
/// read, write or list a folder outside every path it is allowed; every
/// path it is allowed it can still read, and a role that writes a folder
/// writes it. Each attempt's result is in the probe's line.
#[test]
fn no_role_reads_writes_or_lists_the_home_folder_or_outside_its_paths() {
    let every = [
        confine::Role::Decoder,
        confine::Role::Script,
        confine::Role::Instruments,
        confine::Role::Network,
        confine::Role::Updater,
        confine::Role::Interface,
        confine::Role::Sound,
        confine::Role::Core,
    ];
    assert_eq!(every.map(probe_name), EVERY_ROLE, "every role has its case");
    let mut escapes = Vec::new();
    for role in EVERY_ROLE {
        let (home, outside) = escape_folders(role);
        let writable = home.parent().unwrap().join("writable");
        std::fs::create_dir_all(&writable).unwrap();
        let mut environment = vec![("HOME", home.to_str().unwrap()), ("NEOTELETEXT_CONFINE_PROBE_OUTSIDE", outside.to_str().unwrap())];
        let writes = matches!(role, "updater" | "core");
        if writes {
            environment.push(("NEOTELETEXT_CONFINE_PROBE_WRITABLE", writable.to_str().unwrap()));
        }
        let line = probe(role, &environment);
        for expected in ["home=refused/refused/refused;", "outside=refused/refused/refused;", "allowed=all;"] {
            if !line.contains(expected) {
                escapes.push(format!("{role}: not {expected} in {line}"));
            }
        }
        if writes && !line.contains("own-folder=wrote") {
            escapes.push(format!("{role} did not write its folder: {line}"));
        }
        if home.join("escape-written.txt").exists() || outside.join("escape-written.txt").exists() {
            escapes.push(format!("{role} wrote outside its paths"));
        }
        std::fs::remove_dir_all(home.parent().unwrap()).unwrap();
    }
    assert!(escapes.is_empty(), "{}", escapes.join("\n"));
}

/// TODO-8324 (DEC-8322; `sandboxing.md` section 9.11): no role, under its real
/// confinement, can change the mode, owner, times or extended attributes
/// of a file outside every path it is allowed, which Landlock does not
/// cover; each call is refused, or the file is not in the role's own root.
/// The file's mode and modification time are as they were. On the code
/// before, every role changed all four.
#[test]
fn no_role_changes_the_attributes_of_a_file_outside_its_paths() {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    let mut changed = Vec::new();
    for role in EVERY_ROLE {
        let (home, outside) = escape_folders(&format!("attributes-{role}"));
        let file = outside.join("escape-test.txt");
        let before = std::fs::metadata(&file).unwrap();
        let line = probe(role, &[("HOME", home.to_str().unwrap()), ("NEOTELETEXT_CONFINE_PROBE_OUTSIDE", outside.to_str().unwrap())]);
        let attributes = field(&line, "outside-attributes=");
        let expected = ["mode", "owner", "times", "attribute"];
        let each_kept = expected
            .iter()
            .all(|name| [format!("{name}:refused"), format!("{name}:absent")].iter().any(|kept| attributes.split(' ').any(|outcome| outcome == kept)));
        let after = std::fs::metadata(&file).unwrap();
        if !each_kept || after.permissions().mode() != before.permissions().mode() || after.mtime() != before.mtime() {
            changed.push(format!("{role}: {attributes}"));
        }
        std::fs::remove_dir_all(home.parent().unwrap()).unwrap();
    }
    assert!(changed.is_empty(), "attributes changed outside a role's paths:\n{}", changed.join("\n"));
}

/// TODO-8324 (DEC-8322; `sandboxing.md` section 13): no role, under its
/// real confinement, can even name a file outside every path it is
/// allowed, which Landlock does not prevent (`lstat(2)`): in a root of its
/// own, the file is not there. On the code before, every role
/// but the interface and the sound helper saw it.
#[test]
fn no_role_sees_a_file_outside_its_paths() {
    let mut seen = Vec::new();
    for role in EVERY_ROLE {
        let (home, outside) = escape_folders(&format!("named-{role}"));
        let writable = home.parent().unwrap().join("writable");
        std::fs::create_dir_all(&writable).unwrap();
        let line = probe(
            role,
            &[
                ("HOME", home.to_str().unwrap()),
                ("NEOTELETEXT_CONFINE_PROBE_OUTSIDE", outside.to_str().unwrap()),
                ("NEOTELETEXT_CONFINE_PROBE_WRITABLE", writable.to_str().unwrap()),
            ],
        );
        let attributes = field(&line, "outside-attributes=");
        if !attributes.split(' ').any(|outcome| outcome == "named:absent") {
            seen.push(format!("{role}: {attributes}"));
        }
        std::fs::remove_dir_all(home.parent().unwrap()).unwrap();
    }
    assert!(seen.is_empty(), "a file outside a role's paths seen:\n{}", seen.join("\n"));
}

/// How the probe run as `role` with the one call `call` ended
/// (`confine-probe`'s `one_call`): its line, its exit status, and its
/// standard error.
fn one_call(role: &str, call: &str) -> (String, Option<i32>, String) {
    let output =
        Command::new(env!("CARGO_BIN_EXE_confine-probe")).env("NEOTELETEXT_CONFINE_PROBE", role).env("NEOTELETEXT_CONFINE_PROBE_CALL", call).output().unwrap();
    let line = String::from_utf8_lossy(&output.stdout).lines().find(|line| line.starts_with("PROBE")).unwrap_or("none").to_owned();
    (line, output.status.code(), String::from_utf8_lossy(&output.stderr).into_owned())
}

/// TODO-8323 (DEC-8322; `sandboxing.md` section 9.12): the filter is an
/// allow-list that fails closed. In every role a call no helper makes
/// (`syslog(2)`, asking only the size of the kernel's log) ends the
/// process, with the status a death by `SIGSYS` has (128 and its number),
/// and the process says which call on standard error, which the broker
/// relays to the browser's log. On the code before, the call came back
/// with an ordinary error in every role.
#[test]
fn an_unlisted_call_ends_every_role_with_a_report() {
    let report = format!("the system-call filter refused system call {}", libc::SYS_syslog);
    let mut lived = Vec::new();
    for role in EVERY_ROLE {
        let (line, signal, error) = one_call(role, "unlisted");
        if signal != Some(confine::REFUSED_EXIT) || !error.contains(&report) {
            lived.push(format!("{role}: {line}, status {signal:?}, {error}"));
        }
    }
    assert!(lived.is_empty(), "{}", lived.join("\n"));
}

/// TODO-8323: the allow-list's argument rules. No role but the sound
/// helper, whose sound-server clients take them, takes a
/// priority-inheriting lock; no role asks an `ioctl` beyond its few (a
/// terminal's window size), the sound helper's sound-device types aside;
/// each such call ends the process. No role makes a System V semaphore,
/// refused by the deny-list. On the code before, every role made all
/// three calls.
#[test]
fn the_allow_lists_arguments_hold_in_every_role() {
    let mut wrong = Vec::new();
    for role in EVERY_ROLE {
        let ended = |call: &str| one_call(role, call).1 == Some(confine::REFUSED_EXIT);
        let pi_lock = one_call(role, "futex-pi");
        if role == "sound" {
            if pi_lock.0 != "PROBE call=ran" {
                wrong.push(format!("sound: no priority-inheriting lock: {pi_lock:?}"));
            }
        } else if pi_lock.1 != Some(confine::REFUSED_EXIT) {
            wrong.push(format!("{role}: took a priority-inheriting lock: {pi_lock:?}"));
        }
        if role != "sound" && !ended("ioctl") {
            wrong.push(format!("{role}: asked a terminal's window size"));
        }
        let semaphore = one_call(role, "semaphore");
        if semaphore.0 != "PROBE call=refused" {
            wrong.push(format!("{role}: a System V semaphore: {semaphore:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// TODO-8323: the sound helper may ask the range of a scheduling policy's
/// priorities, as `PipeWire`'s client library does before it raises its
/// data thread; every other role is ended for it. On the code before, the
/// filter ended the sound helper too, and with it the browser's sound and
/// the instruments the sound helper starts (the timed processes test,
/// 16 December 2026: "the system-call filter refused system call 147").
#[test]
fn only_the_sound_helper_asks_the_range_of_priorities() {
    let mut wrong = Vec::new();
    for role in EVERY_ROLE {
        let asked = one_call(role, "priority-range");
        let right = if role == "sound" { asked.0 == "PROBE call=ran" } else { asked.1 == Some(confine::REFUSED_EXIT) };
        if !right {
            wrong.push(format!("{role}: {asked:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// TODO-8325 (DEC-8322; `sandboxing.md` section 9.13): no role, under its
/// real confinement, keeps a capability in its own user namespace, in its
/// effective, permitted or bounding set, or can be dumped, or can start a
/// thread that carries a namespace flag (`CLONE_NEWNET`): the filter lets
/// `clone` through only with the C library's own flags for a thread. On
/// the code before, every role held every capability of its namespace,
/// was dumpable, and made the thread in a network namespace of its own.
#[test]
fn no_role_keeps_a_capability_or_starts_a_thread_in_a_namespace() {
    let mut kept = Vec::new();
    for role in EVERY_ROLE {
        let line = probe(role, &[]);
        let held = field(&line, "capabilities=");
        let thread = field(&line, "namespaced-thread=");
        if held != "effective:0 permitted:0 bounding:0 dumpable:0" || thread != "refused" {
            kept.push(format!("{role}: capabilities={held}; namespaced-thread={thread}"));
        }
    }
    assert!(kept.is_empty(), "{}", kept.join("\n"));
}

/// TODO-8326 (DEC-8322; `sandboxing.md` section 9.14): every role runs in
/// a process namespace of its own; the network helpers and the sound
/// helper have a data limit of `SERVICE_MEMORY_BYTES`; and no role
/// speculates indirect branches: its control reads force-disabled
/// (`PR_SPEC_FORCE_DISABLE`, with `PR_SPEC_PRCTL`), or the processor is not
/// affected (0) or offers no control (`-EINVAL`, `-ENXIO`). On the code
/// before, only the interface and the sound helper had a process
/// namespace, the fetcher and the sound helper no data limit, and every
/// role's indirect-branch speculation was left as the kernel's default.
#[test]
fn every_role_has_its_own_processes_a_data_bound_where_due_and_no_branch_speculation() {
    /// `PR_SPEC_PRCTL | PR_SPEC_FORCE_DISABLE` (`include/uapi/linux/prctl.h`).
    const FORCE_DISABLED: i32 = 1 | (1 << 3);
    let mut wrong = Vec::new();
    for role in EVERY_ROLE {
        let line = probe(role, &[]);
        if !field(&line, "PROBE report=").contains("process namespace") {
            wrong.push(format!("{role}: no process namespace: {line}"));
        }
        let bounds = field(&line, "speculation-and-data=");
        let control: i32 = bounds.split(' ').find_map(|part| part.strip_prefix("control:")).and_then(|value| value.parse().ok()).unwrap_or(i32::MIN);
        let data = bounds.split(' ').find_map(|part| part.strip_prefix("data:")).unwrap_or("missing");
        let disabled = control == 0 || control == -libc::EINVAL || control == -libc::ENXIO || control & FORCE_DISABLED == FORCE_DISABLED;
        if !disabled {
            wrong.push(format!("{role}: indirect-branch speculation {control}"));
        }
        if matches!(role, "network" | "sound") && data != confine::SERVICE_MEMORY_BYTES.to_string() {
            wrong.push(format!("{role}: data limit {data}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// DEC-7471 item 6 (REQ-7508, TODO-7513): no role, under its real
/// confinement, can read another process's entries in `/proc` (its
/// environment, command line, `stat` and `status`) or see another process
/// listed there; the interface and the sound helper, which read `/proc`,
/// see only their own process namespace's. Each entry is refused or not
/// there, and the listing is refused, holds no other process, or finds no
/// `/proc` at all in a root of its own (TODO-8324). On the
/// code before, the interface and the sound helper read the other
/// process's command line, `stat` and `status`, and listed every process.
#[test]
fn no_role_reads_or_lists_another_process_in_proc() {
    let mut other = Command::new("sleep").arg("30").env("NEOTELETEXT_PROBE_SECRET", "a-secret").spawn().unwrap();
    let pid = other.id().to_string();
    let mut seen = Vec::new();
    for role in EVERY_ROLE {
        let line = probe(role, &[("NEOTELETEXT_CONFINE_PROBE_OTHER_PID", &pid)]);
        let found = line.split_once("other-process=").map_or("missing", |(_, found)| found);
        let (entries, listed) = found.split_once("; other-pids=").unwrap_or((found, "missing"));
        let entries_hidden = ["environ", "cmdline", "stat", "status"]
            .iter()
            .all(|name| [format!("{name}:refused"), format!("{name}:absent")].iter().any(|hidden| entries.split(' ').any(|entry| entry == hidden)));
        if !entries_hidden || !(listed == "refused" || listed == "0" || listed == "absent") {
            seen.push(format!("{role}: {found}"));
        }
    }
    let _ = other.kill();
    let _ = other.wait();
    assert!(seen.is_empty(), "another process seen: {}", seen.join("\n"));
}

/// The nice value and the processor-time limit of the process `pid`: the
/// nineteenth field of `/proc/<pid>/stat` (`proc_pid_stat(5)`) and the
/// "Max cpu time" line of `/proc/<pid>/limits` (`proc_pid_limits(5)`).
fn priority_and_limit(pid: u32) -> (String, String) {
    /// The nice value's place among the fields after the command's closing
    /// parenthesis, which begin with the state, the third field.
    const NICE_AFTER_COMMAND: usize = 19 - 3;
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let nice = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(NICE_AFTER_COMMAND)).unwrap().to_owned();
    let limits = std::fs::read_to_string(format!("/proc/{pid}/limits")).unwrap();
    let processor_time = limits.lines().find(|line| line.starts_with("Max cpu time")).unwrap().to_owned();
    (nice, processor_time)
}

/// The value of the probe line's field `name`, up to its `;`.
fn field<'a>(line: &'a str, name: &str) -> &'a str {
    line.split_once(name).and_then(|(_, rest)| rest.split_once(';')).map_or("missing", |(found, _)| found)
}

/// Finding P03-1 of the 3 December 2026 review (TODO-7588), decision 94's
/// purpose: no role can give another process of the user's a
/// processor-time limit (`prlimit64`, with which the kernel kills it after
/// one second of work), a lower priority by its number or by its process
/// group (`setpriority`, as `PRIO_USER` would every process of the
/// user's), other processors (`sched_setaffinity`) or another I/O priority
/// (`ioprio_set`); each is refused, or the process is not there to name in
/// the interface's and the sound helper's own process namespace. A helper
/// still reads its own limit and sets its own priority, as the C library
/// does by process 0. The other process is a `sleep` leading a process
/// group of its own, so that the code before changed nothing of the test's
/// but it. On the code before, the decoder, script host, fetcher, updater
/// and trusted core set all five, and the sleeper's priority and limit
/// changed.
#[test]
fn a_helper_cannot_limit_or_reprioritise_another_process() {
    use std::os::unix::process::CommandExt as _;
    let mut sibling = Command::new("sleep").arg("30").process_group(0).spawn().unwrap();
    let pid = sibling.id();
    let before = priority_and_limit(pid);
    let mut reached = Vec::new();
    for role in EVERY_ROLE {
        let line = probe(role, &[("NEOTELETEXT_CONFINE_PROBE_SIBLING", &pid.to_string())]);
        let other = field(&line, "reach-other=");
        let own = field(&line, "reach-own=");
        let untouched = ["limit", "nice", "group", "affinity", "io"]
            .iter()
            .all(|call| [format!("{call}:refused"), format!("{call}:absent")].iter().any(|kept| other.split(' ').any(|entry| entry == kept)));
        if !untouched || own != "limit:allowed nice:allowed" {
            reached.push(format!("{role}: reach-other={other}; reach-own={own}"));
        }
    }
    let after = priority_and_limit(pid);
    let _ = sibling.kill();
    let _ = sibling.wait();
    assert!(reached.is_empty(), "{}", reached.join("\n"));
    assert_eq!(after, before, "the other process's priority or processor-time limit changed");
}

/// Finding P03-4 of the 3 December 2026 review (TODO-7597 section 1): a
/// helper the broker starts from a terminal holds no terminal, since its
/// standard error is a pipe the broker relays, so it cannot make itself the
/// terminal's foreground (`TIOCSPGRP`, with `SIGTTOU` blocked) and read
/// what the user types next. The probe stands for a broker whose
/// controlling terminal and standard error are a pseudo-terminal of its
/// own, and starts each role's helper as the broker does. On the code
/// before, every helper's standard error was the terminal, and the helper
/// took the foreground.
#[test]
fn no_helper_holds_the_terminal_it_was_started_from() {
    let mut held = Vec::new();
    for role in EVERY_ROLE {
        let line = probe("terminal-broker", &[("NEOTELETEXT_CONFINE_PROBE_HELPER_ROLE", role)]);
        if !line.starts_with("PROBE terminals=none;") || line.contains("foreground=taken") {
            held.push(format!("{role}: {line}"));
        }
    }
    assert!(held.is_empty(), "{}", held.join("\n"));
}

/// Finding P06-1 of the 3 December 2026 review (TODO-7592 step 3): no role
/// makes a FIFO or a socket node, even in the folder it writes, where a
/// compromised updater left a FIFO named `manifest` that blocked the
/// launcher's every start; the updater and the trusted core still write
/// their folders. On the code before, both made each.
#[test]
fn no_role_makes_a_special_file() {
    let mut made = Vec::new();
    for role in ["updater", "core"] {
        let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("probe-special-{role}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let line = probe(role, &[("NEOTELETEXT_CONFINE_PROBE_WRITABLE", folder.to_str().unwrap())]);
        let _ = std::fs::remove_dir_all(&folder);
        if field(&line, "special=") != "fifo:refused socket:refused" || !line.contains("own-folder=wrote;") {
            made.push(format!("{role}: {line}"));
        }
    }
    assert!(made.is_empty(), "{}", made.join("\n"));
}
