//! The script-host program as the broker starts it: confined as
//! `Role::Script`, on its pipes (script-api.md section 11.1; DEC-7266;
//! TODO-7292, and what TODO-7338 hands this program: the watchdog, a
//! last batch after a close, a fresh seed for each context).
//!
//! Nothing here asserts how fast this machine is. A script host's limits
//! are on the wall clock, and on a machine with no processor free a
//! script's start alone can pass its limit; a test whose script was
//! stopped for time before it ran is tried again, as the script
//! library's own tests are.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]

#[path = "../../script/tests/common/mod.rs"]
mod common;

use std::ffi::OsString;
use std::io::{BufReader, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use common::{claim, engine, key, lines, opening, tick, with_events};
use confine::{Input, Output, Process, Role, Spawn};
use neoteletext_script::watchdog::WATCHDOG_EXIT_STATUS;
use neoteletext_script::{API_VERSION, InProcess, LinkError, ProcessLink, ScriptLink, Settings, TimeLimits, Watchdog};
use protocol::script::relay::{HostOutput, STEP_DEADLINE, read_host_output};
use protocol::script::{ContextId, ContextOpen, EventKind, FailReason, FromScriptHost, LINK_VERSION, ToScriptHost, read_to_decoder, write_to_host};

/// The script host, started confined as the broker starts it.
fn start() -> Process {
    let program = Path::new(env!("CARGO_BIN_EXE_neoteletext-script-host"));
    let environment = confine::environment(Role::Script);
    let arguments: [OsString; 0] = [];
    confine::spawn(&Spawn { program, arguments: &arguments, role: Role::Script, environment: &environment, writable: None, image: None }).unwrap()
}

/// A script host and the link to it.
fn linked() -> (Process, ProcessLink<BufReader<Output>, Input>) {
    let mut process = start();
    let link = ProcessLink::new(BufReader::new(process.stdout.take().unwrap()), process.stdin.take().unwrap());
    (process, link)
}

/// An opening whose length is its script's.
fn opening_of(context: ContextId, source: &[u8]) -> ContextOpen {
    ContextOpen { source_bytes: u32::try_from(source.len()).unwrap(), ..opening(context) }
}

fn ended(mut process: Process) -> std::process::ExitStatus {
    process.wait().unwrap()
}

/// Section 11.1 and 11.2: a script host says READY, with this link's
/// version and the library's API version, before it reads anything, and
/// reports every layer of its confinement; told nothing more, it ends
/// successfully when its input ends.
#[test]
fn a_script_host_says_it_is_ready_before_it_reads_anything_and_ends_with_its_input() {
    let mut process = start();
    #[cfg(target_os = "linux")]
    assert_eq!(process.report.to_string(), "confines itself at its start");
    let mut output = BufReader::new(process.stdout.take().unwrap());
    let first = read_to_decoder(&mut output).unwrap();
    assert_eq!(first, Some(FromScriptHost::Ready { link_version: LINK_VERSION, api_max: API_VERSION }));
    drop(process.stdin.take());
    assert_eq!(read_to_decoder(&mut output).unwrap(), None, "it said something more");
    assert!(ended(process).success());
}

/// What `link` logs for one fixed run of two contexts: through the trait
/// alone, as a decoder or the runner drives it.
fn drive(link: &mut dyn ScriptLink) -> Result<Vec<String>, LinkError> {
    let mut log = Vec::new();
    for context in [ContextId::Channel, ContextId::Page] {
        let source = "const who = nt.level; nt.addEventListener('tick', (e) => { if (e.tick === 1) console.log(who + ' tick'); });
                      setTimeout(() => console.log(who + ' timer'), 0);
                      nt.addEventListener('keydown', (e) => console.log(who + ' key ' + e.key));";
        let mut open = opening_of(context, source.as_bytes());
        claim(&mut open, &["Enter"]);
        link.open(open, source.as_bytes())?;
    }
    log.extend(lines(&link.step(tick(1, 0))?));
    log.extend(lines(&link.step(with_events(2, 1, vec![key(EventKind::KeyDown, "Enter", 0)]))?));
    link.close(ContextId::Page);
    log.extend(lines(&link.step(tick(3, 2))?));
    link.close(ContextId::Channel);
    Ok(log)
}

/// Section 11.1 ("one interface") and TODO-7292 step 5: the same code
/// drives the scripts in a process of their own and in the caller's, and
/// they do the same.
#[test]
fn the_scripts_do_the_same_in_a_process_of_their_own_as_in_the_callers() {
    let mut in_process = InProcess::new(engine().clone(), Settings { time: TimeLimits::unhurried(), watchdog: None });
    let expected = drive(&mut in_process).unwrap();
    assert_eq!(expected, vec!["page key Enter", "channel key Enter", "page timer", "channel timer", "page tick", "channel tick"]);
    let (process, mut link) = linked();
    assert_eq!(drive(&mut link).unwrap(), expected);
    assert_eq!(link.api_max(), Some(API_VERSION));
    assert!(matches!(link.step(tick(4, 3)), Err(LinkError::Context(_))), "a step after every context closed");
    link.shutdown();
    assert!(ended(process).success());
}

/// Section 3.1 and TODO-7338 item 3: what the one handling of `close`
/// staged leaves in a batch of its own, also when the last context goes
/// and no step follows; and the next page's context opens in the same
/// process, in a new container.
#[test]
fn what_a_close_handler_staged_leaves_in_a_last_batch() {
    let (process, mut link) = linked();
    let source = b"nt.addEventListener('close', () => console.log('closing ' + nt.page.number));";
    link.open(opening_of(ContextId::Page, source), source).and_then(|()| link.step(tick(1, 0))).unwrap();
    link.close(ContextId::Page);
    let closed = link.take_closed();
    let closed: Vec<(ContextId, Vec<String>)> = closed.iter().map(|(context, batch)| (*context, lines(batch))).collect();
    assert_eq!(closed.len(), 1, "{closed:?}");
    assert_eq!(closed[0].0, ContextId::Page);
    assert!(closed[0].1.iter().any(|line| line.starts_with("closing ")), "{closed:?}");
    // The next page, in the same process.
    let next = b"console.log('next page');";
    let opened = link.open(opening_of(ContextId::Page, next), next).and_then(|()| link.step(tick(2, 0)));
    assert_eq!(lines(&opened.unwrap()), vec!["next page"]);
    link.shutdown();
    assert!(ended(process).success());
}

/// Section 13 item 7, TODO-7279 item 3 and TODO-7338 item 4: a context's
/// random numbers start from a seed the script host made fresh from the
/// operating system, so two contexts given the same seed by their
/// decoders draw different numbers. (In the library alone the same seed
/// gives the same numbers, which its own tests hold.)
#[test]
fn a_context_given_the_same_seed_twice_draws_different_numbers() {
    let source = b"const bytes = new Uint8Array(16); crypto.getRandomValues(bytes); console.log(Array.from(bytes).join(',') + ' ' + Math.random());";
    let mut drawn = Vec::new();
    for _ in 0..2 {
        let (process, mut link) = linked();
        let run = link.open(opening_of(ContextId::Page, source), source).and_then(|()| link.step(tick(1, 0)));
        link.shutdown();
        let _ = ended(process);
        drawn.push(lines(&run.unwrap()));
    }
    assert!(drawn[0].len() == 1 && drawn[1].len() == 1, "{drawn:?}");
    assert_ne!(drawn[0], drawn[1], "two contexts with the same seed drew the same numbers");
}

/// The sealed image of the snapshot after the prelude, made as the broker
/// makes it (TODO-7704).
#[cfg(target_os = "linux")]
fn shared_image() -> confine::SharedImage {
    let snapshot = neoteletext_script_snapshot::snapshot().unwrap();
    confine::SharedImage::make(&snapshot.identity_hex(), snapshot.memory_bytes, snapshot.runs()).unwrap()
}

/// A script host given `image`, started confined as the broker starts
/// one, and the link to it.
#[cfg(target_os = "linux")]
fn linked_sharing(image: &confine::SharedImage) -> (Process, ProcessLink<BufReader<Output>, Input>) {
    let program = Path::new(env!("CARGO_BIN_EXE_neoteletext-script-host"));
    let environment = confine::environment(Role::Script);
    let arguments: [OsString; 0] = [];
    let mut process =
        confine::spawn(&Spawn { program, arguments: &arguments, role: Role::Script, environment: &environment, writable: None, image: Some(image) }).unwrap();
    let link = ProcessLink::new(BufReader::new(process.stdout.take().unwrap()), process.stdin.take().unwrap());
    (process, link)
}

/// TODO-7704's copy-on-write image: two script hosts given the one sealed
/// image both map it (the kernel's map of each names the memory file), and
/// still draw different random numbers, since each context's
/// `Math.random` is seeded afresh after the snapshot is restored (finding
/// S-13). On the code before, a script host mapped no image.
#[cfg(target_os = "linux")]
#[test]
fn two_script_hosts_sharing_one_image_draw_different_numbers() {
    let image = shared_image();
    let source = b"console.log(String(Math.random()) + ' ' + String(Math.random()));";
    let mut drawn = Vec::new();
    for _ in 0..2 {
        let (process, mut link) = linked_sharing(&image);
        let run = link.open(opening_of(ContextId::Page, source), source).and_then(|()| link.step(tick(1, 0)));
        // The script host is not dumpable (TODO-8325), so its mappings cannot
        // be read from outside; confine's `a_script_host_cannot_change_the_shared_image`
        // shows a confined script host taking and mapping the image.
        link.shutdown();
        let _ = ended(process);
        drawn.push(lines(&run.unwrap()));
    }
    assert!(drawn[0].len() == 1 && drawn[1].len() == 1, "{drawn:?}");
    assert_ne!(drawn[0], drawn[1], "two script hosts sharing one image drew the same numbers");
}

/// Writes `bytes` to a new script host and gives everything it answers
/// after READY, and how it ended.
fn answers_to(bytes: &[u8]) -> (Vec<FromScriptHost>, std::process::ExitStatus) {
    let mut process = start();
    let mut input = process.stdin.take().unwrap();
    // It may end before it has read everything: that is not this side's
    // failure.
    let _ = input.write_all(bytes);
    drop(input);
    let mut output = BufReader::new(process.stdout.take().unwrap());
    let mut said = Vec::new();
    while let Ok(Some(message)) = read_to_decoder(&mut output) {
        said.push(message);
    }
    (said, ended(process))
}

/// Section 11.2: a message that is malformed, of a kind a script host is
/// never given, or out of its order ends the script host with a FAILED
/// whose reason is the link, and it runs nothing.
#[test]
fn a_message_it_may_not_be_given_ends_it_with_a_failure_of_the_link() {
    let mut step_first = Vec::new();
    write_to_host(&mut step_first, &ToScriptHost::Step(Box::new(tick(1, 0)))).unwrap();
    let mut twice = Vec::new();
    write_to_host(&mut twice, &ToScriptHost::Hello { link_version: LINK_VERSION }).unwrap();
    write_to_host(&mut twice, &ToScriptHost::Hello { link_version: LINK_VERSION }).unwrap();
    let mut other_version = Vec::new();
    write_to_host(&mut other_version, &ToScriptHost::Hello { link_version: LINK_VERSION + 1 }).unwrap();
    let mut orphan = Vec::new();
    write_to_host(&mut orphan, &ToScriptHost::Hello { link_version: LINK_VERSION }).unwrap();
    write_to_host(&mut orphan, &ToScriptHost::Source { context: ContextId::Page, offset: 0, bytes: b"1".to_vec() }).unwrap();
    // A decoder's own message to the trusted core, and a READY, which
    // only a script host says.
    let cases: [(&str, &[u8]); 6] = [
        ("a step before the greeting", &step_first),
        ("two greetings", &twice),
        ("another link's version", &other_version),
        ("a source piece with no opening", &orphan),
        ("a kind that is no script host's", &[1, 0, 0, 0, 0]),
        ("a script host's own kind", &[226, 0, 0, 0, 4, 0, 1, 0, 1]),
    ];
    for (what, bytes) in cases {
        let (said, status) = answers_to(bytes);
        assert_eq!(said.first(), Some(&FromScriptHost::Ready { link_version: LINK_VERSION, api_max: API_VERSION }), "{what}");
        assert!(matches!(said.get(1), Some(FromScriptHost::Failed { reason: FailReason::Link, .. })), "{what}: {said:?}");
        assert_eq!(said.len(), 2, "{what}: {said:?}");
        assert!(!status.success(), "{what}");
    }
}

macro_rules! hostile {
    ($name:literal) => {
        ($name, include_str!(concat!("../../script/tests/hostile/", $name, ".js")))
    };
}

/// The security review's hostile scripts that attack what this program
/// adds, the process and its link (TODO-7336; the review's probe): the
/// top level that never returns, the callback that never returns, the
/// allocation without end, the recursion without end, the string that
/// doubles, and the copies and fills the spike's clock never saw. Run
/// in the confined process under the browser's limits, each is answered
/// or failed for every step, the process ends itself when its container
/// stops, and everything it writes is a message the trusted core relays
/// and the decoder's reader takes. The times are printed, not asserted:
/// the limits themselves are the script library's tests.
#[test]
fn the_reviews_hostile_scripts_are_each_answered_or_failed_and_the_process_ends() {
    const STEPS: u32 = 8;
    let scripts = [
        hostile!("toploop"),
        hostile!("loop"),
        hostile!("alloc"),
        hostile!("recurse"),
        hostile!("recurse2"),
        hostile!("bigstring"),
        hostile!("copy_top"),
        hostile!("copy_cb"),
        hostile!("fill_cb"),
        hostile!("timers"),
        hostile!("budget"),
        hostile!("promises"),
    ];
    for (name, source) in scripts {
        let mut process = start();
        let mut input = process.stdin.take().unwrap();
        let mut output = BufReader::new(process.stdout.take().unwrap());
        let mut asked = protocol::script::link::HostLink::new();
        let mut open = opening_of(ContextId::Page, source.as_bytes());
        open.tick_divisor = 1;
        let mut written = Vec::new();
        asked.open(&mut written, &open, source.as_bytes()).unwrap();
        input.write_all(&written).unwrap();
        input.flush().unwrap();
        let began = Instant::now();
        let mut slowest = Duration::ZERO;
        let mut outcome = String::from("answered every step");
        'steps: for sequence in 1..=STEPS {
            let mut written = Vec::new();
            if asked.step(&mut written, &tick(sequence, u64::from(sequence))).is_err() {
                break;
            }
            // A script host that has ended has closed its pipe.
            if input.write_all(&written).and_then(|()| input.flush()).is_err() {
                break;
            }
            let sent = Instant::now();
            loop {
                // Read as the trusted core reads it first: by kind.
                let relayed = match read_host_output(&mut output) {
                    Ok(Some(HostOutput::ToDecoder(relayed))) => relayed,
                    Ok(Some(HostOutput::Request(_))) => panic!("{name}: a request with no network"),
                    Ok(None) => {
                        outcome = String::from("ended");
                        break 'steps;
                    }
                    Err(error) => panic!("{name}: the trusted core would not relay what it wrote: {error}"),
                };
                let message = read_to_decoder(&mut relayed.frame()).unwrap_or_else(|error| panic!("{name}: the decoder would refuse it: {error}")).unwrap();
                match asked.receive(message) {
                    protocol::script::link::Received::Ready { .. } => {}
                    protocol::script::link::Received::Batch { .. } => {
                        slowest = slowest.max(sent.elapsed());
                        break;
                    }
                    protocol::script::link::Received::Stopped(stopped) => {
                        slowest = slowest.max(sent.elapsed());
                        outcome = format!("failed ({:?}): {}", stopped.reason, stopped.text);
                        assert_ne!(stopped.reason, FailReason::Link, "{name}: {outcome}");
                        break 'steps;
                    }
                    protocol::script::link::Received::Dropped => break 'steps,
                }
            }
        }
        drop(input);
        // Whatever it still writes, it ends: by itself once its container
        // stopped, or with its input.
        let mut rest = Vec::new();
        let _ = output.read_to_end(&mut rest);
        let status = ended(process);
        println!("hostile {name}: {outcome}; slowest answer {slowest:?} (STEP_DEADLINE {STEP_DEADLINE:?}); whole run {:?}; exit {status}", began.elapsed());
        if outcome.starts_with("failed") {
            assert!(!status.success(), "{name}: a stopped container's process ended as if told to");
        }
    }
}

/// The variable that makes this test program the watchdog's subject.
const WATCHED: &str = "NEOTELETEXT_SCRIPT_HOST_TEST_WATCHED";

/// Section 3.2 rule 5(b) and TODO-7338 item 1: the watchdog the program
/// gives every container ends the process with status 70 when an entry
/// is still running `WATCHDOG_GRACE` past its deadline, whatever the
/// thread inside is doing. No script can hold the module that long, since
/// the epoch the watchdog advances at the deadline stops the compiled code
/// (DEC-7699 item 6), so the subject is this test program run again, with
/// an entry that never returns.
#[test]
fn the_watchdog_ends_a_process_whose_entry_never_returns_with_status_70() {
    if std::env::var_os(WATCHED).is_some() {
        let watchdog = Watchdog::ending_the_process().unwrap();
        watchdog.arm(Instant::now() + Duration::from_millis(5));
        // The entry that never returns.
        loop {
            std::thread::park();
        }
    }
    let began = Instant::now();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "the_watchdog_ends_a_process_whose_entry_never_returns_with_status_70", "--nocapture", "--test-threads", "1"])
        .env(WATCHED, "1")
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(WATCHDOG_EXIT_STATUS), "{status}");
    println!("the watchdog ended its process {:?} after it started", began.elapsed());
}

/// A field of `/proc/<pid>/<file>` in kibibytes, by its name.
#[cfg(target_os = "linux")]
fn kibibytes(pid: u32, file: &str, field: &str) -> u64 {
    let text = std::fs::read_to_string(format!("/proc/{pid}/{file}")).unwrap();
    let line = text.lines().find(|line| line.starts_with(field)).unwrap_or_else(|| panic!("{file} has no {field}"));
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

/// Sends `signal` to the process `pid`, which this test started.
#[cfg(target_os = "linux")]
fn signal(pid: u32, signal: &str) {
    assert!(std::process::Command::new("kill").args([signal, &pid.to_string()]).status().unwrap().success());
}

/// Section 3.2 rules 1 and 5 as DEC-7357 was revised (TODO-7409): the
/// script host counts its scripts' time limits on its own processor
/// time, so a script is stopped for the work it did and never for time
/// its process had no processor. The process is held still (`SIGSTOP`,
/// which is to it exactly a machine with no processor free) for more
/// than twice `RUNAWAY_TIME_LIMIT` while a page's top level is running, a
/// top level that needs a fraction of that limit; let go, the script
/// finishes and answers. On the wall clock the limit had passed while
/// it was held, and the script was stopped for time it never had. What
/// a script gains is nothing: one that does work without end is still
/// stopped, by the same limit (the hostile scripts' test above).
#[cfg(target_os = "linux")]
#[test]
fn a_script_whose_process_had_no_processor_is_not_stopped_for_time() {
    use neoteletext_script::limits::RUNAWAY_TIME_LIMIT;
    use std::process::{Command, Stdio};
    /// The turns of the page's top level: 4,000,000 took 0.18 seconds of
    /// the compiled module's work on chunko at a load of 4 (6 December
    /// 2026; 50,000, the count under wasmi, took 6 ms, and ended before
    /// the process was held), so that is well inside the limit even on a
    /// loaded machine and far longer than the 40 ms after which the
    /// process is held.
    const TURNS: u32 = 4_000_000;
    let mut child = Command::new(env!("CARGO_BIN_EXE_neoteletext-script-host")).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let pid = child.id();
    let mut link = ProcessLink::new(BufReader::new(child.stdout.take().unwrap()), child.stdin.take().unwrap());
    // The channel's context first, so that the process has started and
    // made its container before the page opens.
    let channel = b"console.log('channel runs');";
    link.open(opening_of(ContextId::Channel, channel), channel).unwrap();
    assert_eq!(lines(&link.step(tick(1, 0)).unwrap()), vec!["channel runs"]);
    let page = format!("let sum = 0; for (let turn = 0; turn < {TURNS}; turn++) sum += turn; console.log('page ran ' + sum);");
    link.open(opening_of(ContextId::Page, page.as_bytes()), page.as_bytes()).unwrap();
    // Once the top level is under way the process is given no processor.
    std::thread::sleep(Duration::from_millis(40));
    signal(pid, "-STOP");
    let held = 2 * RUNAWAY_TIME_LIMIT + Duration::from_millis(200);
    std::thread::sleep(held);
    signal(pid, "-CONT");
    let began = Instant::now();
    let answered = link.step(tick(2, 1));
    println!("held still for {held:?} from 40 ms into the page's opening; answered {:?} after it was let go", began.elapsed());
    let logged = lines(&answered.unwrap_or_else(|error| panic!("the script was stopped: {error}")));
    assert!(logged.iter().any(|line| line.starts_with("page ran ")), "{logged:?}");
    link.shutdown();
    assert!(child.wait().unwrap().success());
}

/// TODO-7292's measurement, and section 11.1's memory limit as the
/// kernel holds it: how long a script host takes from its start to
/// READY (its confinement and the engine's module compiled) and from an
/// opening to its first batch (a container and a context made), and what
/// the process then holds, printed beside DEC-7263's figures for the
/// spike's script process (about 4.2 MB private and 0.29 MB of the
/// kernel's for a tab). The program confines itself on Linux, so it is
/// started here as any program, for its process number.
#[cfg(target_os = "linux")]
#[test]
fn a_script_hosts_start_and_memory_are_measured_and_its_limit_is_the_kernels() {
    use std::process::{Command, Stdio};
    let began = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_neoteletext-script-host")).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let pid = child.id();
    let mut link = ProcessLink::new(BufReader::new(child.stdout.take().unwrap()), child.stdin.take().unwrap());
    let source = b"let n = 0; nt.addEventListener('tick', () => { n++; });";
    let mut open = opening_of(ContextId::Page, source);
    open.tick_divisor = 1;
    link.open(open, source).unwrap();
    let opened = Instant::now();
    let first = link.step(tick(1, 0));
    let answered = Instant::now();
    // The limit, as the kernel reports it for the running process.
    let limits = std::fs::read_to_string(format!("/proc/{pid}/limits")).unwrap();
    let data = limits.lines().find(|line| line.starts_with("Max data size")).unwrap();
    let held: Vec<&str> = data.split_whitespace().collect();
    // SCRIPT_PROCESS_MEMORY_BYTES, by name: 268,435,456 since DEC-8357
    // (DEC-8338 item 4; it was 134,217,728).
    let limit = neoteletext_script::limits::SCRIPT_PROCESS_MEMORY_BYTES.to_string();
    assert_eq!(held.get(3..5), Some(&[limit.as_str(), limit.as_str()][..]), "{data}");
    first.unwrap();
    for sequence in 2..62 {
        link.step(tick(sequence, u64::from(sequence))).unwrap();
    }
    // The script host proper is the waiter's child in its own process
    // namespace (TODO-8326), and not dumpable (TODO-8325): its `status`,
    // which needs no tracing right, is read, not its `smaps_rollup`.
    let helper = helper_of(pid);
    println!(
        "script host ({}): start to first batch {:?}, of which the opening to its batch {:?}; anonymous resident {} KiB, resident {} KiB, \
         writable data counted against the 131072 KiB limit {} KiB, page tables {} KiB; DEC-7263's spike: about 4300 KiB private, 300 KiB kernel",
        if cfg!(debug_assertions) { "unoptimised" } else { "release" },
        answered.duration_since(began),
        answered.duration_since(opened),
        kibibytes(helper, "status", "RssAnon:"),
        kibibytes(helper, "status", "VmRSS:"),
        kibibytes(helper, "status", "VmData:"),
        kibibytes(helper, "status", "VmPTE:"),
    );
    link.shutdown();
    assert!(child.wait().unwrap().success());
}

/// The resident, the private (anonymous and file) and the anonymous memory
/// of the helper started as `pid` in KiB, from its `status`: the helper is
/// the waiter's child (TODO-8326) and not dumpable (TODO-8325), so its
/// `smaps_rollup`, which needs the right to trace it, cannot be read.
#[cfg(target_os = "linux")]
fn memory_of(pid: u32) -> (u64, u64, u64) {
    let helper = helper_of(pid);
    let anonymous = kibibytes(helper, "status", "RssAnon:");
    (kibibytes(helper, "status", "VmRSS:"), anonymous + kibibytes(helper, "status", "RssFile:"), anonymous)
}

/// The helper a confined program started as `pid` became: the one child of
/// the waiter in its own process namespace (TODO-8326), or `pid` itself
/// before it has one.
#[cfg(target_os = "linux")]
fn helper_of(pid: u32) -> u32 {
    std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))
        .ok()
        .and_then(|children| children.split_whitespace().next().and_then(|child| child.parse().ok()))
        .unwrap_or(pid)
}

/// The kernel's memory charged to this test's cgroup in KiB (cgroup v2's
/// `memory.stat` field `kernel`), when the test runs in a cgroup of its own, such
/// as `systemd-run --user --scope`, as DEC-7263 measured.
#[cfg(target_os = "linux")]
fn kernel_kibibytes() -> Option<u64> {
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").ok()?;
    let path = cgroup.lines().find_map(|line| line.strip_prefix("0::"))?;
    let stat = std::fs::read_to_string(format!("/sys/fs/cgroup{path}/memory.stat")).ok()?;
    let bytes: u64 = stat.lines().find_map(|line| line.strip_prefix("kernel "))?.parse().ok()?;
    Some(bytes / 1024)
}

/// DEC-7263's method, measured again for the wasmtime script host
/// (TODO-7704 step 6): 1, 2, 4 and 8 script hosts at once, each with one
/// page that counts its ticks and logs every tenth, run for 600 ticks; a
/// tab's cost is the growth of the total proportional set size from one
/// process to eight, divided by seven. Each script host is started as the
/// broker starts it, given the sealed image of the snapshot (TODO-7704's
/// copy-on-write image) unless `NT_NO_SHARED_IMAGE=1` has each copy it.
/// `NT_SCRIPT_HOST` names another build of the program to measure,
/// `NT_NETWORK=1` gives the page the network. Run in a release build, in a cgroup of its own for the
/// kernel's memory, as with:
///
/// ```text
/// systemd-run --user --scope cargo test --release -p neoteletext-script-host --test process what_a_tab_costs_in_memory -- --ignored --nocapture
/// ```
#[cfg(target_os = "linux")]
#[test]
#[ignore = "a measurement, run by hand"]
fn what_a_tab_costs_in_memory() {
    const TICKS: u32 = 600;
    let program = std::env::var_os("NT_SCRIPT_HOST").unwrap_or_else(|| env!("CARGO_BIN_EXE_neoteletext-script-host").into());
    let network = std::env::var_os("NT_NETWORK").is_some_and(|value| value == "1");
    // The broker's shared image (TODO-7704), unless `NT_NO_SHARED_IMAGE=1`
    // measures each script host copying the snapshot.
    let image = std::env::var_os("NT_NO_SHARED_IMAGE").is_none_or(|value| value != "1").then(shared_image);
    let environment = confine::environment(Role::Script);
    let arguments: [OsString; 0] = [];
    let source = b"let n = 0; nt.addEventListener('tick', () => { if (++n % 10 === 0) console.log('tick ' + n); });";
    let mut totals = Vec::new();
    for count in [1_u64, 2, 4, 8] {
        let mut hosts = Vec::new();
        for _ in 0..count {
            let spawn = Spawn {
                program: Path::new(&program),
                arguments: &arguments,
                role: Role::Script,
                environment: &environment,
                writable: None,
                image: image.as_ref(),
            };
            let mut child = confine::spawn(&spawn).unwrap();
            let pid = child.id();
            let mut link = ProcessLink::new(BufReader::new(child.stdout.take().unwrap()), child.stdin.take().unwrap());
            let mut open = opening_of(ContextId::Page, source);
            open.tick_divisor = 1;
            open.flags.network = network;
            let began = Instant::now();
            link.open(open, source).unwrap();
            link.step(tick(1, 0)).unwrap();
            let started = began.elapsed();
            for sequence in 2..=TICKS {
                link.step(tick(sequence, u64::from(sequence))).unwrap();
            }
            hosts.push((child, link, pid, started));
        }
        let kernel = kernel_kibibytes();
        let (mut pss, mut private, mut anonymous) = (0, 0, 0);
        for (_, _, pid, _) in &hosts {
            let (one_pss, one_private, one_anonymous) = memory_of(*pid);
            pss += one_pss;
            private += one_private;
            anonymous += one_anonymous;
        }
        let starts: Vec<Duration> = hosts.iter().map(|host| host.3).collect();
        println!(
            "{count} script hosts: resident {pss} KiB in all, private {} KiB and anonymous {} KiB each on average, kernel {kernel:?} KiB in the cgroup; \
             open to first batch {starts:?}",
            private / count,
            anonymous / count
        );
        totals.push((pss, kernel));
        for (mut child, mut link, _, _) in hosts {
            link.shutdown();
            assert!(child.wait().unwrap().success());
        }
    }
    let (first, last) = (totals[0], totals[3]);
    println!(
        "a tab costs {} KiB resident (from one script host to eight, divided by seven); kernel {:?} KiB",
        (last.0 - first.0) / 7,
        last.1.zip(first.1).map(|(eight, one)| (eight.saturating_sub(one)) / 7)
    );
}
