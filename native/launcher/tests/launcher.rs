//! The launcher's life of an update (`installation-and-updates.md`
//! sections 3.1, 4 and 13), on the platform the tests run on, with fake
//! versions whose broker is `launcher-test-broker`: acceptance, trial,
//! commit, rollback of a version that crashes, hangs or says nothing,
//! refusal of a wrongly signed one, and every fault point of the launcher
//! killed in turn, after which the next start runs a complete version and
//! finishes the update.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing, reason = "a test")]

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use launcher::{Chosen, HEALTH_DEADLINE, Launcher, START_DEADLINE};
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use update::accept::{LinuxSigner, Signer};
use update::layout::Layout;
use update::manifest::{Entry, Manifest};
use update::platform::{BUNDLE, Family, MANIFEST, MANIFEST_SIGNATURE, MARKED_PROGRAM, Platform, SIGNATURE_SUFFIX};
use update::state::{State, Trial};
use update::version::Version;

const OLD: Version = Version::new(0, 1, 0);
const NEW: Version = Version::new(0, 2, 0);
/// What the test signer looks for in a broker.
const SIGNED: &[u8] = b"\x02signed=test\x02";
/// A trial that hangs is given this long, not the real deadline: long
/// enough for a loaded machine to start a program it has not run before,
/// which macOS first checks (measured 23 October 2026: over 3 seconds while
/// the workspace's tests ran beside it).
const SHORT_DEADLINE: Duration = Duration::from_secs(15);
/// A deadline no test waits out: a version that is not to hang is given
/// this long, so a loaded machine starting it slowly is not taken for one
/// that hangs.
const NO_DEADLINE_NEEDED: Duration = Duration::from_mins(5);
/// The start deadline a test gives a version that never says it started.
const TEST_START_DEADLINE: Duration = Duration::from_secs(2);
/// The health deadline the slow version's test gives: shorter than its
/// start takes (`launcher-test-broker`'s `SLOW_START`, 6 seconds), so the
/// deadline must count from `started` for it to pass.
const SLOW_TEST_HEALTH_DEADLINE: Duration = Duration::from_secs(3);
/// The fault child's variable: the fixture it runs.
const CHILD: &str = "LAUNCHER_TEST_FAULT_CHILD";
/// The running child's variable: the fixture whose launcher it runs, to
/// be asked to end.
#[cfg(any(unix, windows))]
const RUNNING_CHILD: &str = "LAUNCHER_TEST_RUNNING_CHILD";
/// How long processes asked or made to end are given to be gone: a ceiling,
/// since each wait ends as soon as they are. What it tells apart is a
/// process that ends and one that never does (the test broker and its helper
/// live an hour), so it need only outlast a loaded machine's delays: 5
/// seconds did not in a full gate of 18 December 2026 (TODO-8433).
#[cfg(any(unix, windows))]
const GONE_WITHIN: Duration = Duration::from_mins(1);

/// The platform's signer for tests: on Linux the real one with a test
/// key; elsewhere a check of the test broker's appended signature, since
/// the real check (`codesign`, Authenticode) is the platform's and is
/// exercised end to end with test certificates.
struct TestSigner {
    /// The release key, which signs the Windows manifest (decision 92).
    release: [u8; 32],
}

impl Signer for TestSigner {
    fn release_key(&self) -> Option<&[u8; 32]> {
        Some(&self.release)
    }

    fn check(&self, folder: &Path, _manifest: &Manifest) -> Result<(), String> {
        let broker = fs::read(folder.join(platform().program_path(MARKED_PROGRAM))).map_err(|error| error.to_string())?;
        if broker.windows(SIGNED.len()).any(|window| window == SIGNED) { Ok(()) } else { Err(String::from("not signed by the test signer")) }
    }
}

fn platform() -> Platform {
    Platform::this().unwrap()
}

/// The test's installation, under the test's own folder.
struct Fixture {
    folder: PathBuf,
    layout: Layout,
    pair: Ed25519KeyPair,
}

/// The test key, the same in a fault child as in its parent: made from
/// a fixed seed (RFC 8032 section 7.1's first test secret key).
fn test_pair() -> Ed25519KeyPair {
    let seed = update::from_hex::<32>("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60").unwrap();
    let public = update::from_hex::<32>("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a").unwrap();
    Ed25519KeyPair::from_seed_and_public_key(&seed, &public).unwrap()
}

impl Fixture {
    fn new(name: &str) -> Self {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("launcher-{name}"));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        Self::at(folder)
    }

    fn at(folder: PathBuf) -> Self {
        let family = platform().family();
        let root = folder.join("installation");
        let bundle = (family == Family::Macos).then(|| folder.join("Applications").join(BUNDLE));
        let layout = Layout { family, root, bundle };
        Self { folder, layout, pair: test_pair() }
    }

    fn launcher(&self, deadline: Duration) -> Launcher {
        let signer: Box<dyn Signer> = match platform().family() {
            Family::Linux => Box::new(LinuxSigner { key: Some(self.pair.public_key().as_ref().try_into().unwrap()) }),
            Family::Macos | Family::Windows => Box::new(TestSigner { release: self.pair.public_key().as_ref().try_into().unwrap() }),
        };
        let own = match platform().family() {
            Family::Linux => self.layout.launcher_folder().join("neoteletext"),
            Family::Windows => self.layout.root.join("launcher-a.exe"),
            Family::Macos => self.layout.bundle.clone().unwrap().join("Contents/MacOS/neoteletext-launcher"),
        };
        Launcher { platform: platform(), layout: self.layout.clone(), signer, own, start_deadline: START_DEADLINE, health_deadline: deadline }
    }

    /// A complete version in `folder`, its broker behaving as `behaviour`.
    fn version(&self, folder: &Path, version: Version, behaviour: &str, signed: bool) {
        let platform = platform();
        let mut entries = Vec::new();
        for file in platform.files().into_iter().filter(|file| file.required && !file.path.ends_with(SIGNATURE_SUFFIX)) {
            let path = folder.join(&file.path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let bytes = if file.path == platform.program_path(MARKED_PROGRAM) {
                let mut bytes = fs::read(env!("CARGO_BIN_EXE_launcher-test-broker")).unwrap();
                bytes.extend_from_slice(update::version_mark!("VERSION").replace("VERSION", &version.to_string()).as_bytes());
                bytes.extend_from_slice(format!("\x02behaviour={behaviour}\x02").as_bytes());
                if signed {
                    bytes.extend_from_slice(SIGNED);
                }
                bytes
            } else if file.path.ends_with("neoteletext-launcher") || file.path.ends_with("neoteletext-launcher.exe") {
                b"the launcher of this release".to_vec()
            } else {
                format!("{} of {version}", file.path).into_bytes()
            };
            update::files::write_synced(&path, &bytes, file.executable).unwrap();
            entries.push(Entry { path: file.path.clone(), length: bytes.len() as u64, sha256: update::sha256(&bytes) });
            if platform.family() == Family::Linux {
                let signature = if signed { self.pair.sign(&bytes).as_ref().to_vec() } else { vec![0; 64] };
                fs::write(folder.join(format!("{}{SIGNATURE_SUFFIX}", file.path)), &signature).unwrap();
                entries.push(Entry { path: format!("{}{SIGNATURE_SUFFIX}", file.path), length: 64, sha256: update::sha256(&signature) });
            }
        }
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        let manifest = Manifest { version, platform, files: entries }.to_text();
        fs::write(folder.join(MANIFEST), &manifest).unwrap();
        if platform.signs_manifest() {
            fs::write(folder.join(MANIFEST_SIGNATURE), self.pair.sign(manifest.as_bytes()).as_ref()).unwrap();
        }
    }

    /// `version` installed and current.
    fn install(&self, version: Version, behaviour: &str) {
        match platform().family() {
            Family::Macos => {
                let made = self.folder.join("made");
                self.version(&made, version, behaviour, true);
                let bundle = self.layout.bundle.clone().unwrap();
                fs::create_dir_all(bundle.parent().unwrap()).unwrap();
                fs::rename(made.join(BUNDLE), &bundle).unwrap();
                fs::remove_dir_all(made).unwrap();
            }
            Family::Linux | Family::Windows => {
                self.version(&self.layout.version(version), version, behaviour, true);
                let own = self.launcher(HEALTH_DEADLINE).own;
                fs::create_dir_all(own.parent().unwrap()).unwrap();
                fs::write(&own, b"the launcher running now").unwrap();
                if platform().family() == Family::Windows {
                    fs::write(self.layout.root.join("launcher"), b"a").unwrap();
                }
            }
        }
        fs::create_dir_all(&self.layout.root).unwrap();
        fs::write(self.layout.state(), State::installed(version).to_text()).unwrap();
    }

    fn stage(&self, version: Version, behaviour: &str, signed: bool) {
        self.version(&self.layout.staged(version), version, behaviour, signed);
    }

    fn state(&self) -> State {
        State::parse(&fs::read(self.layout.state()).unwrap()).unwrap()
    }

    fn log(&self) -> String {
        fs::read_to_string(self.folder.join("log")).unwrap_or_default()
    }

    /// Runs the launcher with a start deadline of `start` and a health
    /// deadline of `health`; what it returned.
    fn try_run(&self, start: Duration, health: Duration) -> Result<Option<i32>, String> {
        let launcher = Launcher { start_deadline: start, ..self.launcher(health) };
        launcher.run(&[OsString::from(self.folder.join("log"))])
    }

    /// The trial, as its version and counts of failed starts and of starts
    /// that never started.
    fn trial(&self) -> Option<(Version, u8)> {
        self.state().trial.map(|trial| (trial.version, trial.failed))
    }

    /// Runs the launcher; the test broker is given its log's path as the
    /// browser's argument.
    fn run(&self, deadline: Duration) -> Option<i32> {
        self.launcher(deadline).run(&[OsString::from(self.folder.join("log"))]).unwrap()
    }

    /// The bytes of the broker that runs as `version` once it is the
    /// trial: the installed bundle's on macOS, the version's folder's
    /// elsewhere.
    fn broker_of(&self, version: Version) -> Vec<u8> {
        let program = match platform().family() {
            Family::Macos => self.layout.bundle.clone().unwrap().join("Contents/MacOS").join(MARKED_PROGRAM),
            Family::Linux | Family::Windows => self.layout.version(version).join(platform().program_file(MARKED_PROGRAM)),
        };
        fs::read(program).unwrap()
    }

    /// The staged broker of `version`.
    fn staged_broker(&self, version: Version) -> PathBuf {
        self.layout.staged(version).join(platform().program_path(MARKED_PROGRAM))
    }

    /// The installed version, by its broker's mark.
    fn installed(&self) -> Version {
        let program = match platform().family() {
            Family::Macos => self.layout.bundle.clone().unwrap().join("Contents/MacOS").join(MARKED_PROGRAM),
            Family::Linux | Family::Windows => self.layout.version(self.state().running()).join(platform().program_file(MARKED_PROGRAM)),
        };
        update::mark::find(&fs::read(program).unwrap()).unwrap()
    }
}

/// Section 3.1: a staged version newer than the current one is accepted,
/// tried, found healthy and committed; the old one is kept as previous.
#[test]
fn a_staged_version_is_accepted_tried_and_committed() {
    let fixture = Fixture::new("commit");
    fixture.install(OLD, "healthy");
    assert_eq!(fixture.run(HEALTH_DEADLINE), Some(0));
    assert_eq!(fixture.state(), State::installed(OLD), "nothing to update");
    fixture.stage(NEW, "healthy", true);
    assert_eq!(fixture.run(HEALTH_DEADLINE), Some(0));
    let state = fixture.state();
    assert_eq!((state.current, state.previous, state.trial), (NEW, Some(OLD), None));
    assert_eq!(fixture.installed(), NEW);
    assert_eq!(fixture.log(), "0.1.0 healthy\n0.2.0 healthy\n");
    assert!(!fixture.layout.staged(NEW).exists(), "staging emptied of it");
    if platform().family() == Family::Macos {
        assert_eq!(launcher_previous(&fixture), Some(OLD), "the previous bundle is kept for a rollback");
    }
}

fn launcher_previous(fixture: &Fixture) -> Option<Version> {
    let program = fixture.layout.previous_bundle().join("Contents/MacOS").join(MARKED_PROGRAM);
    fs::read(program).ok().and_then(|bytes| update::mark::find(&bytes).ok())
}

/// Requirement 13.5 and section 13: a broken version, one that crashes,
/// hangs or ends saying nothing, is rolled back, marked bad, and the
/// current one runs; it is never tried again. Only a version that hangs
/// waits out its deadline, so only it is given a short one: the others end
/// of themselves, and a deadline they never need keeps a loaded machine,
/// slow to start a program it has not run before, from being taken for a
/// hang (decision 93). What is asserted is the launcher's own state; the
/// broken version is started at least once, and the starts needed to roll
/// it back, which differ by how it fails, are bounded.
#[test]
fn a_broken_version_is_rolled_back_after_two_starts() {
    /// The launcher's starts, at most, before the test gives up on a
    /// rollback: a version that ends successfully is not retried within a
    /// start, so each of its failed starts is a start of its own.
    const MOST_STARTS: usize = 5;
    for behaviour in ["crash", "hang", "quiet"] {
        let fixture = Fixture::new(&format!("rollback-{behaviour}"));
        fixture.install(OLD, "healthy");
        fixture.stage(NEW, behaviour, true);
        let deadline = if behaviour == "hang" { SHORT_DEADLINE } else { NO_DEADLINE_NEEDED };
        for _ in 0..MOST_STARTS {
            fixture.run(deadline);
            if fixture.state().trial.is_none() {
                break;
            }
        }
        let state = fixture.state();
        assert_eq!(state.current, OLD, "{behaviour}");
        assert_eq!(state.trial, None, "{behaviour}");
        assert!(state.is_bad(NEW), "{behaviour}");
        assert_eq!(state.rolled_back, Some(NEW), "{behaviour}: said once");
        assert_eq!(fixture.installed(), OLD, "{behaviour}");
        let log = fixture.log();
        let tried = log.matches(&format!("0.2.0 {behaviour}")).count();
        assert!(tried >= 1, "{behaviour}: the broken version was started: {log}");
        assert!(log.ends_with("0.1.0 healthy\n"), "{behaviour}: then the current one: {log}");
        // The rollback is said in one start only, and the bad version is
        // never tried again.
        fixture.stage(NEW, behaviour, true);
        fixture.run(deadline);
        assert_eq!(fixture.state().rolled_back, None);
        assert_eq!(fixture.log().matches("0.2.0").count(), tried, "{behaviour}");
    }
}

/// Section 5: a version without the pinned signer's signature, and one
/// whose files are not the ones its manifest names, never run.
#[test]
fn a_version_not_signed_or_not_whole_is_refused() {
    let fixture = Fixture::new("refused");
    fixture.install(OLD, "healthy");
    fixture.stage(NEW, "healthy", false);
    fixture.run(HEALTH_DEADLINE);
    assert_eq!(fixture.state().current, OLD);
    assert!(!fixture.state().is_bad(NEW), "refused is not bad: only a trial that failed is");
    assert!(!fixture.layout.staged(NEW).exists(), "refused and removed");
    assert!(!fixture.log().contains("0.2.0"), "never started");

    let fixture = Fixture::new("truncated");
    fixture.install(OLD, "healthy");
    let newer = Version::new(0, 3, 0);
    fixture.stage(newer, "healthy", true);
    let broker = fixture.layout.staged(newer).join(platform().program_path(MARKED_PROGRAM));
    let bytes = fs::read(&broker).unwrap();
    fs::write(&broker, &bytes[..bytes.len() / 2]).unwrap();
    fixture.run(HEALTH_DEADLINE);
    assert_eq!(fixture.state().current, OLD);
    assert!(!fixture.log().contains("0.3.0"), "never started");
}

/// Decision 87 (finding F-02): what the launcher accepts is its own copy,
/// so a hard link the confined updater made into the staged version
/// before acceptance cannot change the version afterwards, and the
/// launcher keeps nothing under `staging/metadata` but the updater's own
/// files.
#[cfg(unix)]
#[test]
fn a_hard_link_into_staging_cannot_change_an_accepted_version() {
    let fixture = Fixture::new("hard-link");
    fixture.install(OLD, "healthy");
    fixture.stage(NEW, "healthy", true);
    let staged = fixture.staged_broker(NEW);
    let accepted = fs::read(&staged).unwrap();
    let metadata = fixture.layout.staging().join(update::layout::UPDATER_METADATA);
    fs::create_dir_all(&metadata).unwrap();
    let link = metadata.join("kept");
    fs::hard_link(&staged, &link).unwrap();
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).prepare().unwrap(), Chosen::Trial(NEW));
    if link.exists() {
        fs::write(&link, b"#!/bin/sh\necho changed after acceptance\n").unwrap();
    }
    assert!(fixture.broker_of(NEW) == accepted, "the accepted version changed through a hard link");
    assert!(!link.exists(), "a file that is not the updater's own is removed from staging/metadata");
}

/// Decision 87 (finding F-02): a staged version whose folder is a link is
/// refused, and what the link names is left alone.
#[cfg(unix)]
#[test]
fn a_staged_root_that_is_a_link_is_refused() {
    let fixture = Fixture::new("root-link");
    fixture.install(OLD, "healthy");
    let elsewhere = fixture.folder.join("elsewhere").join(NEW.to_string());
    fixture.version(&elsewhere, NEW, "healthy", true);
    fs::create_dir_all(fixture.layout.staging()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, fixture.layout.staged(NEW)).unwrap();
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).prepare().unwrap(), Chosen::Run(OLD));
    let state = fixture.state();
    assert_eq!((state.current, state.trial), (OLD, None));
    assert_eq!(fixture.installed(), OLD);
    assert!(fs::symlink_metadata(fixture.layout.staged(NEW)).is_err(), "the link is removed");
    assert!(elsewhere.join(MANIFEST).is_file(), "what it named is left alone");
}

/// Decision 87 (finding F-02): a write descriptor the updater kept open on
/// a staged file cannot change the version once it is accepted.
#[test]
fn an_open_write_descriptor_cannot_change_an_accepted_version() {
    use std::io::Write as _;
    let fixture = Fixture::new("descriptor");
    fixture.install(OLD, "healthy");
    fixture.stage(NEW, "healthy", true);
    let staged = fixture.staged_broker(NEW);
    let accepted = fs::read(&staged).unwrap();
    let mut kept = fs::OpenOptions::new().write(true).open(&staged).unwrap();
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).prepare().unwrap(), Chosen::Trial(NEW));
    kept.write_all(b"changed after acceptance").unwrap();
    kept.sync_all().unwrap();
    drop(kept);
    assert!(fixture.broker_of(NEW) == accepted, "the accepted version changed through a descriptor kept open");
}

/// Finding F-50: the launcher copies a staged version by its manifest
/// alone, so a large file the updater left beside the release is neither
/// read nor copied, and the release is accepted.
#[test]
fn an_extra_file_in_a_staged_version_is_not_copied() {
    /// Far larger than any release file, and sparse, so it costs nothing.
    const HUGE: u64 = 100 * 1024 * 1024;
    let fixture = Fixture::new("extra");
    fixture.install(OLD, "healthy");
    fixture.stage(NEW, "healthy", true);
    fs::File::create(fixture.layout.staged(NEW).join("extra")).unwrap().set_len(HUGE).unwrap();
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).prepare().unwrap(), Chosen::Trial(NEW));
    if platform().family() != Family::Macos {
        assert!(!fixture.layout.version(NEW).join("extra").exists());
    }
}

/// Finding F-08: a folder under `staging/` that is refused is removed and
/// leaves no mark, so one folder made by a compromised updater cannot
/// stop a genuine release of that version being accepted later.
#[test]
fn a_refused_candidate_does_not_freeze_a_later_genuine_version() {
    let fixture = Fixture::new("refused-then-genuine");
    fixture.install(OLD, "healthy");
    fs::create_dir_all(fixture.layout.staged(NEW)).unwrap();
    fs::write(fixture.layout.staged(NEW).join("junk"), b"not a release").unwrap();
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).prepare().unwrap(), Chosen::Run(OLD));
    assert!(!fixture.state().is_bad(NEW), "a refusal is not a failed trial");
    assert!(!fixture.layout.staged(NEW).exists(), "refused and removed");
    fixture.stage(NEW, "healthy", true);
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).prepare().unwrap(), Chosen::Trial(NEW));
}

/// Finding F-08: one start examines at most
/// `MAX_CANDIDATES_PER_START` staged versions, newest first, however many
/// folders the updater left; the next start goes on.
#[test]
fn a_start_examines_a_bounded_number_of_candidates() {
    use launcher::MAX_CANDIDATES_PER_START;
    let fixture = Fixture::new("bounded-candidates");
    fixture.install(OLD, "healthy");
    fixture.stage(NEW, "healthy", true);
    let junk: Vec<Version> = (0..=MAX_CANDIDATES_PER_START).map(|at| Version::new(0, 3, u16::try_from(at).unwrap())).collect();
    for version in &junk {
        fs::create_dir_all(fixture.layout.staged(*version)).unwrap();
    }
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).prepare().unwrap(), Chosen::Run(OLD), "the genuine one waits");
    let (next, examined) = junk.split_at(1);
    for version in examined {
        assert!(!fixture.layout.staged(*version).exists(), "{version}: examined, refused and removed");
    }
    assert!(fixture.layout.staged(next[0]).exists(), "the oldest junk waits for the next start");
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).prepare().unwrap(), Chosen::Trial(NEW));
    assert!(junk.iter().all(|version| !fixture.state().is_bad(*version)));
}

/// Decision 93 (finding F-09): a trial whose broker never says it started
/// before its start deadline is ended, and not counted as a failed start:
/// a computer slow to start a new program is not a broken version.
#[test]
fn a_trial_killed_before_started_is_not_counted() {
    let fixture = Fixture::new("not-started");
    fixture.install(OLD, "healthy");
    fixture.stage(NEW, "mute", true);
    let result = fixture.try_run(TEST_START_DEADLINE, SHORT_DEADLINE);
    assert_eq!(fixture.trial(), Some((NEW, 0)), "not counted as failed: {result:?}");
    assert!(!fixture.state().is_bad(NEW));
    if platform().family() != Family::Macos {
        assert_eq!(result, Ok(Some(0)), "the current version runs this time");
        assert!(fixture.log().ends_with("0.1.0 healthy\n"), "{}", fixture.log());
    }
}

/// Decision 93: a trial the launcher was running when the launcher itself
/// ended (its state still marks it running) is counted as failed at the
/// next start.
#[test]
fn a_trial_running_when_the_launcher_died_is_counted() {
    let fixture = Fixture::new("launcher-died");
    fixture.install(OLD, "healthy");
    fixture.stage(NEW, "healthy", true);
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).prepare().unwrap(), Chosen::Trial(NEW));
    let mut state = fixture.state();
    state.trial = state.trial.map(|trial| Trial { running: true, not_started: 0, ..trial });
    fs::write(fixture.layout.state(), state.to_text()).unwrap();
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).prepare().unwrap(), Chosen::Trial(NEW));
    assert_eq!(fixture.state().trial, Some(Trial { version: NEW, failed: 1, not_started: 1, running: false }));
}

/// Decision 93 (finding F-09): a trial that said it started and then
/// ended successfully before it was found healthy, as when the user quits
/// at once, is not counted.
#[test]
fn a_clean_quit_before_health_is_not_counted() {
    let fixture = Fixture::new("quits");
    fixture.install(OLD, "healthy");
    fixture.stage(NEW, "quits", true);
    assert_eq!(fixture.run(NO_DEADLINE_NEEDED), Some(0));
    assert_eq!(fixture.trial(), Some((NEW, 0)));
    assert_eq!(fixture.log(), "0.2.0 quits\n", "not retried");
}

/// Decision 93 (finding F-09): the health deadline counts from `started`,
/// so a version slow to start, but healthy once started, is committed,
/// not counted as a crash and rolled back.
#[test]
fn a_slow_start_is_not_counted_as_a_crash() {
    let fixture = Fixture::new("slow");
    fixture.install(OLD, "healthy");
    fixture.stage(NEW, "slow", true);
    assert_eq!(fixture.try_run(NO_DEADLINE_NEEDED, SLOW_TEST_HEALTH_DEADLINE), Ok(Some(0)));
    let state = fixture.state();
    assert_eq!((state.current, state.trial), (NEW, None), "committed");
    assert!(!state.is_bad(NEW));
}

/// A start that tries a broken trial again keeps the installation's lock
/// to itself, however many other references to its lock there are. On
/// macOS a program being started holds every descriptor its parent had
/// open until the system has checked it: a lock stayed held up to 147 ms
/// after it was closed, in a third of tries with programs never run before
/// (measured 24 October 2026), and a start that closed its lock and opened
/// it again then found it held, by its own closed descriptor, and ran the
/// trial as if another start had chosen it, uncounted (one run in 64 of
/// this file). Here a duplicate of the start's first lock descriptor,
/// made through `/dev/fd` as a program being started has one, is held
/// throughout.
#[cfg(target_os = "macos")]
#[test]
fn a_start_trying_again_keeps_its_lock() {
    use std::os::unix::fs::MetadataExt as _;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    /// How often the lock is looked for.
    const LOOK: Duration = Duration::from_millis(1);
    let fixture = Fixture::new("try-again");
    fixture.install(OLD, "healthy");
    fixture.stage(NEW, "crash", true);
    let (stop, lock) = (Arc::new(AtomicBool::new(false)), fixture.layout.lock());
    let holder = {
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            let lock = loop {
                if let Ok(metadata) = fs::metadata(&lock) {
                    break metadata.ino();
                }
                std::thread::sleep(LOOK);
            };
            let mut held = None;
            while held.is_none() && !stop.load(Ordering::Relaxed) {
                // Opening /dev/fd/N on macOS duplicates descriptor N
                // (fdesc(5)); its device is fdesc's, its inode the file's.
                held = fs::read_dir("/dev/fd")
                    .unwrap()
                    .filter_map(Result::ok)
                    .filter(|entry| fs::metadata(entry.path()).is_ok_and(|metadata| metadata.ino() == lock))
                    .find_map(|entry| fs::File::open(entry.path()).ok());
                std::thread::sleep(LOOK);
            }
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(LOOK);
            }
            held.is_some()
        })
    };
    let result = fixture.launcher(NO_DEADLINE_NEEDED).run(&[OsString::from(fixture.folder.join("log"))]);
    stop.store(true, Ordering::Relaxed);
    assert!(holder.join().unwrap(), "a duplicate of the lock was held");
    let state = fixture.state();
    assert_eq!((state.current, state.trial), (OLD, None), "rolled back in this start: {result:?}, {state:?}");
    assert!(state.is_bad(NEW));
    assert_eq!(fixture.log(), "0.2.0 crash\n0.2.0 crash\n0.1.0 healthy\n");
}

/// Finding F-19: macOS checks the bundle it is about to exchange in by the
/// pinned signer, so a `previous/` bundle carrying the current version's
/// mark but not the signer's signature is never rolled back to.
#[cfg(target_os = "macos")]
#[test]
fn a_previous_bundle_not_signed_is_not_rolled_back_to() {
    let fixture = Fixture::new("previous-unsigned");
    fixture.install(OLD, "healthy");
    fixture.stage(NEW, "crash", true);
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).prepare().unwrap(), Chosen::Trial(NEW));
    assert_eq!(launcher_previous(&fixture), Some(OLD));
    let made = fixture.folder.join("unsigned");
    fixture.version(&made, OLD, "healthy", false);
    fs::copy(made.join(platform().program_path(MARKED_PROGRAM)), fixture.layout.previous_bundle().join("Contents/MacOS").join(MARKED_PROGRAM)).unwrap();
    let result = fixture.launcher(NO_DEADLINE_NEEDED).run(&[OsString::from(fixture.folder.join("log"))]);
    assert!(fixture.installed() == NEW, "the unsigned bundle was exchanged in: {result:?}, {}", fixture.log());
    assert!(result.is_err(), "nothing runs: {result:?}");
    assert!(!fixture.log().contains("0.1.0"), "{}", fixture.log());
}

/// Whether process `pid` is alive.
#[cfg(unix)]
fn alive(pid: i32) -> bool {
    std::process::Command::new("/bin/kill").args(["-0", &pid.to_string()]).stderr(std::process::Stdio::null()).status().unwrap().success()
}

/// Whether process `pid` is alive: `tasklist` lists it.
#[cfg(windows)]
fn alive(pid: i32) -> bool {
    let listed = std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"]).output().unwrap();
    String::from_utf8_lossy(&listed.stdout).contains(&format!("\"{pid}\""))
}

/// Ends process `pid` outright: `SIGKILL`, or `TerminateProcess`, which no
/// program can hear.
fn kill_outright(pid: i32) -> bool {
    #[cfg(unix)]
    let ended = std::process::Command::new("/bin/kill").args(["-9", &pid.to_string()]).status();
    #[cfg(windows)]
    let ended = std::process::Command::new("taskkill").args(["/PID", &pid.to_string(), "/F"]).stdout(std::process::Stdio::null()).status();
    ended.is_ok_and(|status| status.success())
}

/// Waits up to [`GONE_WITHIN`] for every one of `pids` to end; those
/// still running are killed, and returned.
#[cfg(any(unix, windows))]
fn left_after_waiting(pids: &[i32]) -> Vec<i32> {
    let started = std::time::Instant::now();
    while pids.iter().any(|&pid| alive(pid)) && started.elapsed() < GONE_WITHIN {
        std::thread::sleep(Duration::from_millis(100));
    }
    let left: Vec<i32> = pids.iter().copied().filter(|&pid| alive(pid)).collect();
    for &pid in &left {
        kill_outright(pid);
    }
    left
}

/// Not a test of its own: the launcher the termination test runs in a
/// process of its own, to be asked to end.
#[cfg(any(unix, windows))]
#[test]
fn running_child() {
    let Some(folder) = std::env::var_os(RUNNING_CHILD) else { return };
    let fixture = Fixture::at(PathBuf::from(folder));
    fixture.run(NO_DEADLINE_NEEDED);
}

/// TODO-2006, REQ-667: a launcher asked to end by `SIGTERM`, as `kill`
/// asks, ends its broker and every process the broker started, then
/// itself. On the code before, the launcher alone ended, and the broker,
/// in a process group of its own, ran on with its helpers.
#[cfg(unix)]
#[test]
fn a_launcher_asked_to_end_ends_its_broker_and_every_helper() {
    let launcher_ended = launcher_ended_by("terminated", "-TERM");
    assert!(launcher_ended, "the launcher ended once its broker had");
}

/// TODO-2006, REQ-667, DEC-973: a launcher killed outright (`SIGKILL`, or
/// a crash), which no handler hears, still leaves no broker or helper
/// running: the broker's standard input is a pipe only the launcher
/// writes to, and its end tells the broker its launcher has gone. On the
/// code before, the broker and its helpers ran on with no parent.
#[cfg(unix)]
#[test]
fn a_launcher_killed_outright_leaves_no_broker_or_helper() {
    launcher_ended_by("killed", "-KILL");
}

/// TODO-2006, REQ-667, DEC-2432: on Windows a launcher ended outright
/// (`taskkill /F`, Task Manager's End task, a crash), which no program can
/// hear, still leaves no broker or helper running: the end of the
/// broker's standard input tells it its launcher has gone, as on Unix.
#[cfg(windows)]
#[test]
fn a_launcher_ended_outright_on_windows_leaves_no_broker_or_helper() {
    launcher_ended_by("killed", "");
}

/// Runs a launcher in a process of its own with a broker that serves and
/// has started a helper, sends the launcher `signal` (as `kill` takes it),
/// and requires the broker and the helper gone within [`GONE_WITHIN`].
/// Returns whether the launcher had ended by then.
#[cfg(any(unix, windows))]
fn launcher_ended_by(name: &str, signal: &str) -> bool {
    let fixture = Fixture::new(name);
    fixture.install(OLD, "serves");
    let mut launcher = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "running_child", "--nocapture", "--test-threads=1"])
        .env(RUNNING_CHILD, &fixture.folder)
        .spawn()
        .unwrap();
    let helpers_file = fixture.folder.join("log.helpers");
    let started = std::time::Instant::now();
    let pids = loop {
        let pids: Vec<i32> = fs::read_to_string(&helpers_file).unwrap_or_default().lines().filter_map(|line| line.parse().ok()).collect();
        if pids.len() == 2 {
            break pids;
        }
        assert!(started.elapsed() < NO_DEADLINE_NEEDED, "the broker never started its helper");
        std::thread::sleep(Duration::from_millis(50));
    };
    let pid = i32::try_from(launcher.id()).unwrap();
    #[cfg(unix)]
    assert!(std::process::Command::new("/bin/kill").args([signal, &pid.to_string()]).status().unwrap().success());
    // Windows has only the one way, outright.
    #[cfg(windows)]
    {
        let _ = signal;
        assert!(kill_outright(pid));
    }
    let asked = std::time::Instant::now();
    while launcher.try_wait().unwrap().is_none() && asked.elapsed() < GONE_WITHIN {
        std::thread::sleep(Duration::from_millis(50));
    }
    let launcher_ended = launcher.try_wait().unwrap().is_some();
    if !launcher_ended {
        let _ = launcher.kill();
        let _ = launcher.wait();
    }
    let left = left_after_waiting(&pids);
    assert!(left.is_empty(), "the broker or its helper outlived the launcher ({signal}): {left:?} of {pids:?}");
    launcher_ended
}

/// Finding F-34: a broker that crashes leaves no helper behind; the
/// launcher ends its whole process group after it ends.
#[cfg(unix)]
#[test]
fn a_broker_that_crashes_leaves_no_helper() {
    let fixture = Fixture::new("orphan");
    fixture.install(OLD, "healthy");
    fixture.stage(NEW, "orphan", true);
    fixture.run(NO_DEADLINE_NEEDED);
    let helpers = fs::read_to_string(fixture.folder.join("log.helpers")).unwrap();
    let helpers: Vec<i32> = helpers.lines().map(|line| line.parse().unwrap()).collect();
    assert!(!helpers.is_empty(), "the broken broker left helpers");
    let left = left_after_waiting(&helpers);
    assert!(left.is_empty(), "helpers outlived their broker: {left:?}");
}

/// A missing or unreadable state file is rebuilt from what is installed.
#[test]
fn a_lost_state_is_rebuilt_from_what_is_installed() {
    let fixture = Fixture::new("lost");
    fixture.install(OLD, "healthy");
    fs::write(fixture.layout.state(), b"not a state").unwrap();
    assert_eq!(fixture.run(HEALTH_DEADLINE), Some(0));
    assert_eq!(fixture.state(), State::installed(OLD));
}

/// Finding F-80: a state file too long to be one is rebuilt, as any other
/// that is not one is, rather than stopping the browser from starting.
#[test]
fn a_state_too_long_is_rebuilt() {
    let fixture = Fixture::new("too-long");
    fixture.install(OLD, "healthy");
    fs::write(fixture.layout.state(), vec![b'x'; 3 * 1024]).unwrap();
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).read_state(), Ok(State::installed(OLD)));
}

/// Finding F-80: a state rebuilt from what is installed accepts each
/// version by its pinned signer, and makes the newest the trial, so a
/// version never found healthy is tried, not made current.
#[cfg(not(target_os = "macos"))]
#[test]
fn a_lost_state_puts_the_newest_version_on_trial() {
    let fixture = Fixture::new("lost-newest");
    fixture.install(OLD, "healthy");
    fixture.version(&fixture.layout.version(NEW), NEW, "healthy", true);
    let unsigned = Version::new(0, 3, 0);
    fixture.version(&fixture.layout.version(unsigned), unsigned, "healthy", false);
    fs::write(fixture.layout.state(), b"not a state").unwrap();
    let state = fixture.launcher(HEALTH_DEADLINE).read_state().unwrap();
    assert_eq!(state.current, OLD);
    assert_eq!(state.trial.map(|trial| trial.version), Some(NEW), "the newest signed version is the trial, the unsigned one passed over");
}

/// Finding F-80: a state naming a current version that is not installed
/// is rebuilt from what is, rather than failing to start.
#[cfg(not(target_os = "macos"))]
#[test]
fn a_current_version_not_installed_falls_back_to_what_is() {
    let fixture = Fixture::new("missing-current");
    fixture.install(OLD, "healthy");
    fs::write(fixture.layout.state(), State::installed(Version::new(0, 5, 0)).to_text()).unwrap();
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).run(&[OsString::from(fixture.folder.join("log"))]), Ok(Some(0)));
    assert_eq!(fixture.log(), "0.1.0 healthy\n");
    assert_eq!(fixture.state().current, OLD);
}

/// The launcher's fault points in the life of an update.
fn fault_points() -> Vec<&'static str> {
    let mut points =
        vec!["state-written-before-rename", "state-renamed", "accept-written", "trial-counted", "trial-started", "commit-before-write", "commit-written"];
    match platform().family() {
        Family::Macos => points.extend(["accept-copied", "bundle-exchanged", "previous-discarded", "previous-moved"]),
        Family::Linux => points.extend(["accept-copied", "accept-moved", "launcher-written", "launcher-exchanged"]),
        Family::Windows => points.extend(["accept-copied", "accept-moved"]),
    }
    points
}

/// Not a test of its own: the launcher a fault test runs in a process of
/// its own, ended at its fault point.
#[test]
fn fault_child() {
    let Some(folder) = std::env::var_os(CHILD) else { return };
    let fixture = Fixture::at(PathBuf::from(folder));
    fixture.run(HEALTH_DEADLINE);
}

/// Section 13, "every step killed": the launcher ended at each of its
/// fault points during an update; the next start runs a complete version
/// and finishes the update.
#[cfg(debug_assertions)]
#[test]
fn the_launcher_killed_at_every_step_still_starts_and_finishes_the_update() {
    for point in fault_points() {
        let fixture = Fixture::new(&format!("fault-{point}"));
        fixture.install(OLD, "healthy");
        fixture.stage(NEW, "healthy", true);
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fault_child", "--nocapture", "--test-threads=1"])
            .env(CHILD, &fixture.folder)
            .env(update::fault::VARIABLE, point)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(update::fault::EXIT_CODE), "{point}: the child ended at its fault point");
        let installed = fixture.installed();
        assert!(installed == OLD || installed == NEW, "{point}: a complete version is installed");
        assert_eq!(fixture.run(HEALTH_DEADLINE), Some(0), "{point}: the next start runs");
        let state = fixture.state();
        assert_eq!((state.current, state.trial), (NEW, None), "{point}: the update finished");
        assert!(!state.is_bad(NEW), "{point}");
        assert_eq!(fixture.installed(), NEW, "{point}");
    }
}

/// Section 7 on Linux: a release whose launcher differs replaces it by
/// exchanging the folders, and keeps the old one until the new one has
/// started a healthy version.
#[cfg(target_os = "linux")]
#[test]
fn a_launcher_release_exchanges_the_launcher_folder() {
    let fixture = Fixture::new("launcher-release");
    fixture.install(OLD, "healthy");
    fixture.stage(NEW, "healthy", true);
    fixture.run(HEALTH_DEADLINE);
    let launcher = fixture.layout.launcher_folder().join("neoteletext");
    assert_eq!(fs::read(&launcher).unwrap(), b"the launcher of this release");
    assert_eq!(fs::read(fixture.layout.root.join("bin.old/neoteletext")).unwrap(), b"the launcher running now");
    fixture.run(HEALTH_DEADLINE);
    assert!(!fixture.layout.root.join("bin.old").exists(), "forgotten once the new launcher started a healthy version");
}

/// How long a start that copies nothing is given to choose what it runs:
/// far longer than it takes (it reads a few small files), and short enough
/// that a start that waits for ever fails its test promptly.
#[cfg(unix)]
const CHOSEN_WITHIN: Duration = Duration::from_secs(20);

/// Makes a FIFO at `path` with the system's `mkfifo`, as a compromised
/// updater could in its staging folder with `mknod`.
#[cfg(unix)]
fn make_fifo(path: &Path) {
    assert!(std::process::Command::new("mkfifo").arg(path).status().unwrap().success(), "mkfifo {}", path.display());
}

/// TODO-7592 (finding P06-1 of the security review of 3 December 2026): a
/// FIFO the confined updater left as a staged version's `manifest` is
/// refused without waiting, and its folder is removed in the same start,
/// so no later start meets it. Before the fix the launcher's open of the
/// FIFO waited for a writer that never came, at every start, holding the
/// installation's lock; the bounded wait turns that into a failure.
#[cfg(unix)]
#[test]
fn a_fifo_staged_as_the_manifest_is_refused_and_removed_without_waiting() {
    let fixture = Fixture::new("fifo-manifest");
    fixture.install(OLD, "healthy");
    let staged = fixture.layout.staged(NEW);
    fs::create_dir_all(&staged).unwrap();
    let fifo = staged.join(MANIFEST);
    make_fifo(&fifo);
    // The launcher is made in the thread: its signer is not one to send.
    let (sender, receiver) = std::sync::mpsc::channel();
    let folder = fixture.folder.clone();
    std::thread::spawn(move || {
        let _ = sender.send(Fixture::at(folder).launcher(HEALTH_DEADLINE).prepare());
    });
    let Ok(chosen) = receiver.recv_timeout(CHOSEN_WITHIN) else {
        // Opened for reading and writing, a FIFO has its writer, which
        // frees the thread still waiting in its open.
        let _writer = fs::OpenOptions::new().read(true).write(true).open(&fifo);
        panic!("the launcher still waited on a FIFO named {MANIFEST} after {CHOSEN_WITHIN:?}");
    };
    assert_eq!(chosen, Ok(Chosen::Run(OLD)), "the current version runs");
    assert!(fs::symlink_metadata(&staged).is_err(), "refused and removed");
    assert!(!fixture.state().is_bad(NEW), "a refusal is not a failed trial");
    fixture.stage(NEW, "healthy", true);
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).prepare().unwrap(), Chosen::Trial(NEW), "a genuine release of that version is then accepted");
}

/// TODO-7592 (finding P06-1's recovery): a name under `staging/` that
/// looks like a version and is not a folder (a plain file, or a FIFO) is
/// refused and removed as a folder is. Before the fix the removal failed
/// on anything but a folder, so as many such names as one start examines,
/// each newer than a genuine staged release, were met again at every start
/// and the genuine release was never reached.
#[test]
fn a_staged_name_that_is_not_a_folder_is_removed_and_cannot_hold_back_updates() {
    use launcher::MAX_CANDIDATES_PER_START;
    let fixture = Fixture::new("not-a-folder");
    fixture.install(OLD, "healthy");
    fixture.stage(NEW, "healthy", true);
    let junk: Vec<Version> = (0..MAX_CANDIDATES_PER_START).map(|at| Version::new(0, 3, u16::try_from(at).unwrap())).collect();
    for version in &junk {
        fs::write(fixture.layout.staged(*version), b"not a folder").unwrap();
    }
    #[cfg(unix)]
    {
        let first = fixture.layout.staged(junk[0]);
        fs::remove_file(&first).unwrap();
        make_fifo(&first);
    }
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).prepare().unwrap(), Chosen::Run(OLD), "the genuine one waits behind the newer names");
    for version in &junk {
        assert!(fs::symlink_metadata(fixture.layout.staged(*version)).is_err(), "{version}: examined, refused and removed");
    }
    assert_eq!(fixture.launcher(HEALTH_DEADLINE).prepare().unwrap(), Chosen::Trial(NEW), "the next start reaches the genuine release");
}

/// TODO-7596 (finding P06-3 of the security review of 3 December 2026):
/// where the manifest is signed, a staged version whose `manifest.sig` is
/// not the release key's is refused before any file is copied. The
/// launcher runs in a process of its own with the fault point that ends it
/// once a copy is complete: before the fix it copied every file the
/// manifest named and ended there, leaving the copy; now it never reaches
/// the point, and it starts the current version.
#[cfg(debug_assertions)]
#[test]
fn a_manifest_not_signed_is_refused_before_anything_is_copied() {
    if !platform().signs_manifest() {
        // macOS: the bundle's signature can only be checked on the copy;
        // the bound on what is copied is tested in `update`'s `copy` tests.
        return;
    }
    let fixture = Fixture::new("manifest-not-signed");
    fixture.install(OLD, "healthy");
    fixture.stage(NEW, "healthy", true);
    fs::write(fixture.layout.staged(NEW).join(MANIFEST_SIGNATURE), [0_u8; 64]).unwrap();
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "fault_child", "--nocapture", "--test-threads=1"])
        .env(CHILD, &fixture.folder)
        .env(update::fault::VARIABLE, "accept-copied")
        .status()
        .unwrap();
    assert_ne!(status.code(), Some(update::fault::EXIT_CODE), "the launcher copied the version before it checked the manifest's signature");
    assert!(status.success(), "the launcher refused the version and ran the current one");
    let copies: Vec<PathBuf> =
        fs::read_dir(fixture.layout.versions()).unwrap().map(|entry| entry.unwrap().path()).filter(|path| *path != fixture.layout.version(OLD)).collect();
    assert_eq!(copies, Vec::<PathBuf>::new(), "nothing is copied into versions/");
    assert!(!fixture.layout.staged(NEW).exists(), "refused and removed");
    let state = fixture.state();
    assert_eq!((state.current, state.trial), (OLD, None));
    assert!(!state.is_bad(NEW), "a refusal is not a failed trial");
    assert!(!fixture.log().contains(&NEW.to_string()), "never started");
}
