//! The sandbox from the parent's side: what a helper is given, and that
//! it is not started when it cannot be confined (decision 58).

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]

use super::*;
use crate::environment;
use std::io::{BufRead as _, BufReader};

/// What a spawned copy of this test binary does: prints its environment.
const PROBE: &str = "NEOTELETEXT_CONFINE_ENVIRONMENT_PROBE";

/// The probe: run by `a_helper_gets_only_the_environment_it_is_given`,
/// never on its own.
#[test]
fn environment_probe() {
    if std::env::var_os(PROBE).is_none() {
        return;
    }
    for (name, value) in std::env::vars_os() {
        println!("ENV {}={}", name.to_string_lossy(), value.to_string_lossy());
    }
}

/// Requirement 3.7: a helper's environment is exactly what the trusted
/// core passes; nothing of the core's own leaks. Before this, every
/// helper inherited the core's whole environment. It is given what a
/// decoder is given: on Windows a container cannot be made without the
/// user's profile folders, and without its container a decoder is not
/// started (decision 58).
#[test]
fn a_helper_gets_only_the_environment_it_is_given() {
    let program = std::env::current_exe().unwrap();
    let arguments = [OsString::from("--exact"), OsString::from("spawn::tests::environment_probe"), OsString::from("--nocapture")];
    let mut environment = environment(Role::Decoder);
    environment.extend([(OsString::from(PROBE), OsString::from("1")), (OsString::from("NEOTELETEXT_GIVEN"), OsString::from("yes"))]);
    let mut process =
        spawn(&Spawn { program: &program, arguments: &arguments, role: Role::Decoder, environment: &environment, writable: None, image: None }).unwrap();
    let output = process.stdout.take().unwrap();
    let names: Vec<String> = BufReader::new(output)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| line.strip_prefix("ENV ").map(|rest| rest.split('=').next().unwrap_or("").to_owned()))
        .collect();
    let _ = process.wait();
    assert!(names.contains(&String::from("NEOTELETEXT_GIVEN")), "{names:?}");
    // Nothing of the core's environment that was not passed, such as
    // its path or shell, is there.
    let passed: Vec<String> = environment.iter().map(|(name, _)| name.to_string_lossy().into_owned()).collect();
    for leaked in ["HOME", "PATH", "USER", "SHELL", "TMPDIR", "USERPROFILE", "APPDATA"].into_iter().filter(|name| !passed.iter().any(|given| given == name)) {
        assert!(!names.contains(&String::from(leaked)), "{leaked} leaked: {names:?}");
    }
    assert!(!process.report.layers.is_empty(), "{}", process.report);
}

/// Decision 58: a helper whose container cannot be made is not
/// started. Without the user's profile folders in its environment an
/// `AppContainer` cannot be created; the code before started the helper
/// with the restricted token alone instead, which is how this crate's
/// own environment test had run unseen without its container.
#[cfg(windows)]
#[test]
fn a_helper_whose_container_cannot_be_made_is_not_started() {
    let program = std::env::current_exe().unwrap();
    let arguments = [OsString::from("--exact"), OsString::from("spawn::tests::environment_probe")];
    let started = spawn(&Spawn { program: &program, arguments: &arguments, role: Role::Decoder, environment: &[], writable: None, image: None });
    let refused = match started {
        Ok(mut process) => {
            let _ = process.kill();
            let _ = process.wait();
            format!("started: {}", process.report)
        }
        Err(error) => error.to_string(),
    };
    assert!(refused.starts_with("cannot start in its AppContainer"), "{refused}");
}

#[test]
fn a_report_reads_as_a_list() {
    let report = Report { layers: vec!["network namespace".into(), "Landlock".into(), "seccomp".into()] };
    assert_eq!(report.to_string(), "network namespace, Landlock, seccomp");
}

/// What a spawned copy of this test binary reaches as the interface: the
/// listener's port, and the file it must not read.
#[cfg(windows)]
const INTERFACE_PORT: &str = "NEOTELETEXT_CONFINE_INTERFACE_PORT";
#[cfg(windows)]
const INTERFACE_FILE: &str = "NEOTELETEXT_CONFINE_INTERFACE_FILE";
/// An address on the internet the interface must not reach (Cloudflare's
/// resolver, which answers TLS on 443).
#[cfg(windows)]
const INTERNET: &str = "1.1.1.1:443";
/// How long a connection may take to be refused or not answered.
#[cfg(any(target_os = "macos", windows))]
const CONNECT_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

/// The interface probe: run by
/// `the_interface_reaches_no_network_and_no_user_file`, never on its own.
#[cfg(windows)]
#[test]
fn interface_probe() {
    let (Some(port), Some(file)) = (std::env::var_os(INTERFACE_PORT), std::env::var_os(INTERFACE_FILE)) else {
        return;
    };
    let reach = |address: String| {
        address.parse().ok().and_then(|address| std::net::TcpStream::connect_timeout(&address, CONNECT_WAIT).ok()).map_or("refused", |_| "connected")
    };
    let loopback = reach(format!("127.0.0.1:{}", port.to_string_lossy()));
    let internet = reach(String::from(INTERNET));
    let read = std::fs::read(file).map_or("refused", |_| "read");
    println!("REACH loopback={loopback}; internet={internet}; file={read}");
}

/// Decision 90 (finding F-04): the interface runs in an `AppContainer`
/// with no capabilities, so it reaches no network and reads none of the
/// user's files. Before, under its restricted token at low integrity, it
/// connected to this test's listener and read a file in the user's
/// profile folder.
#[cfg(windows)]
#[test]
fn the_interface_reaches_no_network_and_no_user_file() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let profile = std::path::PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
    let file = profile.join("neoteletext-confine-probe.txt");
    std::fs::write(&file, b"the user's").unwrap();
    let program = std::env::current_exe().unwrap();
    let arguments = [OsString::from("--exact"), OsString::from("spawn::tests::interface_probe"), OsString::from("--nocapture")];
    let mut environment = environment(Role::Interface);
    environment.extend([(OsString::from(INTERFACE_PORT), OsString::from(port.to_string())), (OsString::from(INTERFACE_FILE), file.clone().into_os_string())]);
    let mut process =
        spawn(&Spawn { program: &program, arguments: &arguments, role: Role::Interface, environment: &environment, writable: None, image: None }).unwrap();
    let output = process.stdout.take().unwrap();
    let line = BufReader::new(output).lines().map_while(Result::ok).filter(|line| line.starts_with("REACH")).last().unwrap_or_default();
    let _ = process.wait();
    let _ = std::fs::remove_file(&file);
    drop(listener);
    for expected in ["loopback=refused", "internet=refused", "file=refused"] {
        assert!(line.contains(expected), "{expected}: {line} ({})", process.report);
    }
    assert!(process.report.layers.iter().any(|layer| layer == "AppContainer"), "{}", process.report);
}

/// What a copy of this test binary does, run as the interface: declares a
/// path on the channel it was started with.
const DECLARER_PROBE: &str = "NEOTELETEXT_CONFINE_DECLARER_PROBE";

/// The probe: run by `the_interface_alone_has_a_channel_to_the_broker`,
/// never on its own.
#[test]
fn declarer_probe() {
    if std::env::var_os(DECLARER_PROBE).is_none() {
        return;
    }
    let mut declarer = crate::broker::Declarer::from_parent().unwrap();
    declarer.declare(&crate::broker::Declaration { paths: vec![String::from("/declared.tti")], keep: true }).unwrap();
    println!("DECLARED");
}

/// DEC-1551 item 3: the interface reaches the broker on its own channel,
/// under its real sandbox, and is believed once the broker has acknowledged;
/// no other role is given one. Before this nothing but the core's pipes
/// reached the interface.
#[test]
fn the_interface_alone_has_a_channel_to_the_broker() {
    use std::sync::{Arc, Mutex};

    let program = std::env::current_exe().unwrap();
    let arguments = [OsString::from("--exact"), OsString::from("spawn::tests::declarer_probe"), OsString::from("--nocapture")];
    let mut environment = environment(Role::Interface);
    environment.push((OsString::from(DECLARER_PROBE), OsString::from("1")));
    let start = |role| spawn(&Spawn { program: &program, arguments: &arguments, role, environment: &environment, writable: None, image: None }).unwrap();

    let mut decoder = start(Role::Decoder);
    assert!(decoder.broker_side.is_none(), "only the interface has one");
    let _ = decoder.kill();
    let _ = decoder.wait();

    let mut interface = start(Role::Interface);
    let heard = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&heard);
    crate::broker::server::hear_declarations(interface.broker_side.take().unwrap(), Arc::new(move |declaration| recorded.lock().unwrap().push(declaration)));
    let output: Vec<String> = BufReader::new(interface.stdout.take().unwrap()).lines().map_while(Result::ok).collect();
    let _ = interface.wait();
    assert!(output.iter().any(|line| line.contains("DECLARED")), "{output:?}");
    assert_eq!(*heard.lock().unwrap(), [crate::broker::Declaration { paths: vec![String::from("/declared.tti")], keep: true }]);
}

/// What a spawned copy of this test binary reaches as a fetcher: a TCP
/// listener's, a UDP server's and a second UDP socket's ports on this
/// computer, the last the one it tries to point the handed UDP socket at.
#[cfg(any(target_os = "macos", windows))]
const HANDED_PORTS: &str = "NEOTELETEXT_CONFINE_HANDED_PORTS";

/// The probe: run by `a_fetcher_has_no_network_but_the_sockets_the_broker_hands_it`,
/// never on its own. It tries the network itself, then asks the broker.
#[cfg(any(target_os = "macos", windows))]
#[test]
fn handed_probe() {
    use std::io::Write as _;
    let Some(ports) = std::env::var_os(HANDED_PORTS) else { return };
    let ports = ports.to_string_lossy().into_owned();
    let ports: Vec<u16> = ports.split(',').map(|port| port.parse().unwrap()).collect();
    let [tcp_port, udp_port, elsewhere_port] = ports[..] else { panic!("three ports: {ports:?}") };
    let refused = |result: io::Result<()>| result.map_or_else(|error| format!("refused ({:?})", error.kind()), |()| String::from("done"));
    let own_tcp = refused(std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], tcp_port).into(), CONNECT_WAIT).map(drop));
    let own_udp = refused(std::net::UdpSocket::bind("127.0.0.1:0").and_then(|socket| socket.send_to(b"own", ("127.0.0.1", udp_port))).map(drop));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let connector = crate::broker::connect::connector().unwrap();
    let handed_tcp = refused(
        connector.tcp("127.0.0.1", tcp_port, until).map_err(|error| io::Error::other(error.to_string())).and_then(|(mut socket, _)| socket.write_all(b"ping")),
    );
    let (handed_udp, heard, redirected) = match connector.udp("127.0.0.1", udp_port, until) {
        Ok((udp, _)) => {
            // An answer that never comes is a failure, not a probe that
            // waits for ever and a test that waits on it.
            udp.set_read_timeout(Some(CONNECT_WAIT)).unwrap();
            let handed_udp = refused(udp.send(b"quic").map(drop));
            let mut answer = [0_u8; 8];
            let heard = refused(udp.recv(&mut answer).map(drop));
            let redirected = refused(udp.send_to(b"elsewhere", ("127.0.0.1", elsewhere_port)).map(drop));
            (handed_udp, heard, redirected)
        }
        // Where the broker hands none (Windows, TODO-7525).
        Err(error) => (format!("refused ({error})"), String::from("none"), String::from("none")),
    };
    println!("HANDED own-tcp={own_tcp}; own-udp={own_udp}; handed-tcp={handed_tcp}; handed-udp={handed_udp}; heard={heard}; redirected={redirected}");
}

/// REQ-7490, REQ-7491, DEC-7502 item 8, on macOS and Windows (Linux's is
/// `confine/tests/probe.rs`): a fetcher started under its sandbox cannot
/// open a TCP connection or send UDP itself, but uses the TCP and UDP
/// sockets the broker connects and hands it, and cannot point the UDP one
/// anywhere else. On the code before it connected by itself (and macOS's
/// `a_fetcher_reaches_this_computer_only_when_allowed` connected once the
/// local network was allowed).
#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_fetcher_has_no_network_but_the_sockets_the_broker_hands_it() {
    use std::io::Read as _;
    use std::net::IpAddr;
    use std::sync::Arc;

    use crate::broker::connect::{Grant, Judge, Refusal, Verdict};

    struct ThisComputer;
    impl Judge for ThisComputer {
        fn name(&self, _: &str) -> Option<Refusal> {
            None
        }
        fn address(&self, ip: IpAddr) -> Verdict {
            Verdict { refusal: (!ip.is_loopback()).then_some(Refusal::NotListed), local: true }
        }
    }

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let elsewhere = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let (tcp_port, udp_port, elsewhere_address) = (listener.local_addr().unwrap().port(), server.local_addr().unwrap().port(), elsewhere.local_addr().unwrap());
    let program = std::env::current_exe().unwrap();
    let arguments = [OsString::from("--exact"), OsString::from("spawn::tests::handed_probe"), OsString::from("--nocapture")];
    let mut environment = environment(Role::Network);
    environment.push((OsString::from(HANDED_PORTS), OsString::from(format!("{tcp_port},{udp_port},{}", elsewhere_address.port()))));
    let mut process =
        spawn(&Spawn { program: &program, arguments: &arguments, role: Role::Network, environment: &environment, writable: None, image: None }).unwrap();
    let grant = Grant { judge: Arc::new(ThisComputer), proxy: None, udp_port: Some(udp_port), only: None };
    crate::broker::connect::serve_connector(&mut process, "fetcher", grant).unwrap();
    // Nothing here waits for ever on a probe that failed, and nothing waits
    // on a clock: the listener is read only once the probe has said its
    // connection was made, which the listener's backlog then holds; the
    // echo, which answers the probe while it runs, and the socket the probe
    // tries to redirect to, each take what arrives until an empty datagram
    // of the test's own, sent once the probe has ended.
    let echo_address = server.local_addr().unwrap();
    let echo = std::thread::spawn(move || {
        let mut arrived = Vec::new();
        let mut datagram = [0_u8; 16];
        loop {
            let (count, from) = server.recv_from(&mut datagram).unwrap();
            if count == 0 {
                return arrived;
            }
            server.send_to(&datagram[..count], from).unwrap();
            arrived.push(datagram[..count].to_vec());
        }
    });
    let line = BufReader::new(process.stdout.take().unwrap()).lines().map_while(Result::ok).find(|line| line.starts_with("HANDED")).unwrap_or_default();
    let _ = process.wait();
    let waker = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    for address in [echo_address, elsewhere_address] {
        waker.send_to(b"", address).unwrap();
    }
    let mut redirected = Vec::new();
    let mut datagram = [0_u8; 16];
    while let (count @ 1.., _) = elsewhere.recv_from(&mut datagram).unwrap() {
        redirected.push(datagram[..count].to_vec());
    }
    assert!(line.contains("handed-tcp=done"), "the probe made no handed TCP connection: {line:?} ({})", process.report);
    let (mut accepted, _) = listener.accept().unwrap();
    let mut ping = [0_u8; 4];
    accepted.read_exact(&mut ping).unwrap();
    assert_eq!(&ping, b"ping", "the handed TCP socket reached the listener");
    // What the probe's own and redirected datagrams reached is what arrived,
    // not what its send said: Windows's AppContainer firewall drops them
    // after the send has succeeded (measured in the Windows virtual machine
    // on 3 December 2026), where macOS's sandbox refuses the send.
    // Where the broker hands no UDP socket (Windows, TODO-7525), none
    // reaches anything: a socket it handed could be pointed anywhere there.
    let echoed: &[&[u8]] = if crate::broker::connect::HANDS_UDP { &[b"quic"] } else { &[] };
    assert_eq!(echo.join().unwrap(), echoed, "the handed UDP socket alone reached its peer: {line}");
    assert_eq!(redirected, Vec::<Vec<u8>>::new(), "the handed UDP socket was pointed elsewhere: {line}");
    let udp_expected: &[&str] = if crate::broker::connect::HANDS_UDP { &["handed-udp=done", "heard=done"] } else { &["handed-udp=refused"] };
    for expected in ["own-tcp=refused", "handed-tcp=done"].iter().chain(udp_expected) {
        assert!(line.contains(expected), "{expected}: {line} ({})", process.report);
    }
}

/// What a copy of this test binary does, run as a decoder: lists the
/// descriptors it holds.
#[cfg(unix)]
const DESCRIPTORS_PROBE: &str = "NEOTELETEXT_CONFINE_DESCRIPTORS_PROBE";

/// The probe: run by `a_helper_holds_only_its_own_descriptors_while_others_are_made`
/// and `a_descriptor_left_inheritable_does_not_reach_a_helper`, never on
/// its own.
#[cfg(unix)]
#[test]
fn descriptors_probe() {
    if std::env::var_os(DESCRIPTORS_PROBE).is_none() {
        return;
    }
    println!("DESCRIPTORS {:?}", crate::unix::open_descriptors());
}

/// Starts this test binary as a decoder that lists the descriptors it holds,
/// and returns that list as it printed it.
#[cfg(unix)]
fn descriptors_of_a_helper() -> String {
    let program = std::env::current_exe().unwrap();
    let arguments = [OsString::from("--exact"), OsString::from("spawn::tests::descriptors_probe"), OsString::from("--nocapture")];
    let mut environment = environment(Role::Decoder);
    environment.push((OsString::from(DESCRIPTORS_PROBE), OsString::from("1")));
    let mut process =
        spawn(&Spawn { program: &program, arguments: &arguments, role: Role::Decoder, environment: &environment, writable: None, image: None }).unwrap();
    let line = BufReader::new(process.stdout.take().unwrap())
        .lines()
        .map_while(Result::ok)
        .find_map(|line| line.strip_prefix("DESCRIPTORS ").map(str::to_owned))
        .unwrap_or_default();
    let _ = process.wait();
    line
}

/// REQ-673 and REQ-674 (TODO-1994): a confined helper holds what it is
/// given and what it opens itself, and nothing else, even while another
/// thread of its parent makes descriptors as it starts. On macOS the
/// standard library makes a socket or a pipe and sets it close-on-exec in a
/// second call, so a helper started between the two held the descriptor for
/// its whole life; the broker's single-instance listener and file dialog
/// make such descriptors on threads of their own. Linux makes them
/// close-on-exec atomically. What a helper opens itself is measured first,
/// with nothing else being made: on macOS a decoder opens the system log's
/// socket.
#[cfg(unix)]
#[test]
fn a_helper_holds_only_its_own_descriptors_while_others_are_made() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// How many helpers are started while other threads make descriptors:
    /// on the Mac, on the code before, about one start in five held one
    /// (19 of 100, measured on 3 November 2026), so this many leave no
    /// doubt; they take about 20 milliseconds each there.
    const STARTS: usize = 100;
    /// Threads making descriptors at once.
    const MAKERS: usize = 2;

    let own = descriptors_of_a_helper();
    assert!(own.starts_with("[0, 1, 2"), "a helper holds its standard input, output and error: {own}");
    let stop = Arc::new(AtomicBool::new(false));
    let makers: Vec<_> = (0..MAKERS)
        .map(|_| {
            let making = Arc::clone(&stop);
            std::thread::spawn(move || {
                while !making.load(Ordering::Relaxed) {
                    let pair = std::os::unix::net::UnixStream::pair();
                    let pipe = io::pipe();
                    drop((pair, pipe));
                }
            })
        })
        .collect();
    let held: Vec<String> = (0..STARTS).map(|_| descriptors_of_a_helper()).collect();
    stop.store(true, Ordering::Relaxed);
    for maker in makers {
        maker.join().unwrap();
    }
    let wrong: Vec<&String> = held.iter().filter(|line| **line != own).collect();
    assert!(wrong.is_empty(), "{} of {STARTS} helpers held other descriptors than their own {own}: {wrong:?}", wrong.len());
}

/// REQ-673 and REQ-674 (TODO-1994), and finding P03-6 of the 3 December
/// 2026 review (TODO-7597 section 3): a descriptor its parent holds without
/// close-on-exec, as a system library may leave one or as whatever started
/// the browser may have handed it one, does not reach a helper, on macOS
/// or on Linux. Before, every helper was given it: on macOS until
/// DEC-2345, and on Linux until this test ran there too.
#[cfg(unix)]
#[test]
fn a_descriptor_left_inheritable_does_not_reach_a_helper() {
    /// The number the parent's descriptor is given or exceeds: far above
    /// the few a new helper opens itself, and below the 256 descriptors
    /// macOS allows a process by default (`launchctl limit maxfiles`) and
    /// the 1024 Linux does (`RLIMIT_NOFILE`'s usual soft limit).
    const HIGH: i32 = 100;

    let (reader, _writer) = io::pipe().unwrap();
    let inheritable = crate::unix::inheritable_copy(&reader, HIGH).unwrap();
    let number = std::os::fd::AsRawFd::as_raw_fd(&inheritable);
    let held = descriptors_of_a_helper();
    assert!(!held.contains(&number.to_string()), "the helper was given descriptor {number}: {held}");
}
