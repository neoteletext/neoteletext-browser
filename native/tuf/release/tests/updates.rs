//! The release tool and the updater together (`installation-and-updates.md`
//! sections 3.1, 9, 10 and 13), on the platform the tests run on: a test
//! identity; a release laid out, signed for Linux, listed, compressed and
//! published; a local HTTPS host serving the repository; the updater's
//! client checking it and staging the release whole. Then every bad
//! repository the design names is refused: a target that does not match
//! its metadata, expired metadata, metadata signed by the wrong key, an
//! older repository after a newer one (rollback), a root below threshold
//! and a root replaced by keys the old root never signed. A root rotated
//! by both old and new keys is accepted.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing, reason = "a test")]

mod connector;

use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use update::platform::{BUNDLE, CHOOSER_BUNDLE, Family, MANIFEST_SIGNATURE, MARKED_PROGRAM, PROGRAMS, Platform};
use update::version::Version;
use updater::{Config, Https};

const VERSION: Version = Version::new(0, 2, 0);

fn release(arguments: &[&str]) {
    let output = Command::new(env!("CARGO_BIN_EXE_neoteletext-release")).args(arguments).output().unwrap();
    assert!(output.status.success(), "neoteletext-release {arguments:?}: {}", String::from_utf8_lossy(&output.stderr));
}

fn release_fails(arguments: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_neoteletext-release")).args(arguments).output().unwrap();
    assert!(!output.status.success(), "neoteletext-release {arguments:?} succeeded");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// The test's folder, empty.
fn scratch(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("updates-{name}"));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

/// The host, ended when dropped.
struct Host(Child);

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The host on a port it chooses and holds from the start (TODO-1996):
/// a port found free and let go before the host bound it could be taken
/// in between, by a process a sibling test started that inherited the
/// probe's socket. Returns the host and its port.
fn serve(repository: &Path, identity: &Path) -> (Host, u16) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_neoteletext-test-host"))
        .args([text(repository), text(&identity.join("host.pem")), text(&identity.join("host.key.pem")), String::from("localhost:0")])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let port = line.trim_end().strip_prefix("listening on localhost:").and_then(|port| port.parse().ok()).unwrap_or_else(|| panic!("{line}"));
    (Host(child), port)
}

/// Everything a test works with.
struct Fixture {
    folder: PathBuf,
    identity: PathBuf,
    repository: PathBuf,
    port: u16,
    _host: Host,
}

fn key(fixture: &Fixture, name: &str) -> String {
    format!("file:{}", text(&fixture.identity.join(format!("keys/{name}.pk8"))))
}

impl Fixture {
    /// A test identity, release `VERSION` published, and a host serving it.
    fn new(name: &str) -> Self {
        let folder = scratch(name);
        let identity = folder.join("identity");
        // The identity's port is the host's, which it chooses once it has
        // the identity's certificate: the identity is made, the host
        // started, and the port then written into the identity.
        release(&["test-identity", &text(&identity), "--host", "localhost", "--port", "0"]);
        let repository = folder.join("repository");
        let (host, port) = serve(&repository, &identity);
        std::fs::write(identity.join("port"), format!("{port}\n")).unwrap();
        let fixture = Self { folder: folder.clone(), identity, repository, port, _host: host };
        fixture.publish(VERSION, &[]);
        fixture
    }

    /// Lays out, signs, lists, compresses and publishes `version`.
    fn publish(&self, version: Version, extra: &[&str]) {
        self.publish_for(Platform::this().unwrap(), version, extra);
    }

    /// Lays out, signs, lists, compresses and publishes `version` for
    /// `platform`; its broker carries the version's mark.
    fn publish_for(&self, platform: Platform, version: Version, extra: &[&str]) {
        let programs = self.folder.join(format!("programs-{platform}-{version}"));
        std::fs::create_dir_all(&programs).unwrap();
        for program in PROGRAMS {
            let mut bytes = format!("{program} {version}");
            if program == MARKED_PROGRAM {
                bytes.push_str(&update::version_mark!("VERSION").replace("VERSION", &version.to_string()));
            }
            std::fs::write(programs.join(platform.program_file(program)), bytes).unwrap();
        }
        let built = self.folder.join(format!("built/{platform}/{version}"));
        release(&["layout", platform.name(), &version.to_string(), &text(&programs), &text(&built)]);
        match platform.family() {
            Family::Linux => release(&["sign-linux", &text(&built), &version.to_string(), &key(self, "linux-release")]),
            Family::Macos => {
                // The bundle's seal, which codesign writes; the updater
                // checks only the manifest's hashes.
                let helper_seal = built.join(BUNDLE).join(CHOOSER_BUNDLE).join("Contents/_CodeSignature/CodeResources");
                std::fs::create_dir_all(helper_seal.parent().unwrap()).unwrap();
                std::fs::write(helper_seal, b"the chooser's seal").unwrap();
                let seal = built.join(BUNDLE).join("Contents/_CodeSignature/CodeResources");
                std::fs::create_dir_all(seal.parent().unwrap()).unwrap();
                std::fs::write(seal, "<plist/>").unwrap();
                release(&["manifest", &text(&built), platform.name(), &version.to_string()]);
            }
            Family::Windows => release(&["sign-windows", &text(&built), &version.to_string(), &key(self, "linux-release")]),
        }
        let targets = self.folder.join(format!("targets-{platform}-{version}"));
        let _ = std::fs::remove_dir_all(&targets);
        release(&["targets", &text(&built), platform.name(), &text(&targets)]);
        let mut arguments = vec![
            String::from("publish"),
            text(&self.repository),
            text(&self.identity.join("root.json")),
            text(&targets),
            String::from("--targets"),
            key(self, "targets"),
            String::from("--snapshot"),
            key(self, "snapshot"),
            String::from("--timestamp"),
            key(self, "timestamp"),
        ];
        arguments.extend(extra.iter().map(|argument| (*argument).to_owned()));
        release(&arguments.iter().map(String::as_str).collect::<Vec<_>>());
    }

    /// The updater's client, with its own staging folder.
    fn client(&self, staging: &str) -> Config {
        connector::serve();
        let tls_root = std::fs::read(self.identity.join("tls-root.der")).unwrap();
        let staging = self.folder.join(staging);
        std::fs::create_dir_all(&staging).unwrap();
        Config {
            https: Https::new("localhost", self.port, Some(&tls_root), None).unwrap().allowing_this_computer(),
            host: String::from("localhost"),
            port: self.port,
            root: std::fs::read(self.identity.join("root.json")).unwrap(),
            staging,
            platform: Platform::this().unwrap(),
        }
    }

    fn metadata(&self) -> PathBuf {
        self.repository.join("metadata")
    }
}

fn block<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(future)
}

/// Section 3.1: the newest version is learnt, then staged whole.
#[test]
fn a_published_release_is_checked_and_staged_whole() {
    let fixture = Fixture::new("staged");
    let client = fixture.client("staging");
    assert_eq!(block(client.check()), Ok(Some(VERSION)));
    assert!(client.last_success().is_some());
    block(client.download(VERSION)).unwrap();
    let staged = client.staging.join(VERSION.to_string());
    let manifest = update::accept::complete(&staged, Platform::this().unwrap()).unwrap();
    assert_eq!(manifest.version, VERSION);
    assert!(!client.staging.join(format!("{VERSION}{}", updater::PARTIAL)).exists());
    // A second publish adds a newer version, and the check learns it.
    fixture.publish(Version::new(0, 3, 0), &[]);
    assert_eq!(block(client.check()), Ok(Some(Version::new(0, 3, 0))));
}

/// Section 13, "bad releases": a release file that is not the one the
/// targets metadata names is refused, fetched again three times, and
/// nothing is staged.
#[test]
fn a_target_that_does_not_match_its_metadata_is_refused() {
    let fixture = Fixture::new("corrupt");
    let program = Platform::this().unwrap().program_path("neoteletext-decoder");
    let name = Path::new(&program).file_name().unwrap().to_str().unwrap().to_owned();
    let mut corrupted = 0;
    for path in update::files::list_files(&fixture.repository.join("targets"), usize::MAX).unwrap() {
        // Consistent snapshots: `<hash>.<version>/<platform>/<file>.gz`.
        if path.ends_with(&format!("/{name}.gz")) {
            let file = fixture.repository.join("targets").join(&path);
            let mut bytes = std::fs::read(&file).unwrap();
            let last = bytes.len() - 1;
            bytes[last] ^= 0xff;
            std::fs::write(&file, bytes).unwrap();
            corrupted += 1;
        }
    }
    assert_eq!(corrupted, 1);
    let client = fixture.client("staging");
    let refused = block(client.download(VERSION)).unwrap_err();
    assert!(refused.contains("hash") || refused.contains("digest") || refused.contains("match"), "{refused}");
    assert!(!client.staging.join(VERSION.to_string()).exists(), "nothing staged");
}

/// Metadata past its expiry is refused (requirement 13.8): a frozen host
/// shows "Updates unavailable" after the timestamp's 7 days.
#[test]
fn expired_metadata_is_refused() {
    let fixture = Fixture::new("expired");
    fixture.publish(Version::new(0, 3, 0), &["--timestamp-days", "-1"]);
    let refused = block(fixture.client("staging").check()).unwrap_err();
    assert!(refused.to_lowercase().contains("expire"), "{refused}");
}

/// Metadata whose signature is not its role's key's is refused; the
/// release tool itself refuses to sign a role with another role's key.
#[test]
fn metadata_signed_by_the_wrong_key_is_refused() {
    let fixture = Fixture::new("wrong-key");
    let wrong = key(&fixture, "snapshot");
    let said = release_fails(&["timestamp", &text(&fixture.repository), &text(&fixture.identity.join("root.json")), "--timestamp", &wrong]);
    assert!(said.contains("signing keys"), "{said}");
    // A signature changed by one digit: no longer the timestamp key's.
    let stamp = fixture.metadata().join("timestamp.json");
    let original = std::fs::read_to_string(&stamp).unwrap();
    let at = original.find("\"sig\": \"").unwrap() + "\"sig\": \"".len();
    let digit = &original[at..=at];
    let flipped = if digit == "0" { "1" } else { "0" };
    std::fs::write(&stamp, format!("{}{flipped}{}", &original[..at], &original[at + 1..])).unwrap();
    let refused = block(fixture.client("staging").check()).unwrap_err();
    assert!(refused.contains("signature") || refused.contains("threshold") || refused.contains("verif"), "{refused}");
}

/// Versions only increase: once the client has seen a newer repository, an
/// older one served again is refused (requirement 13.8).
#[test]
fn an_older_repository_after_a_newer_one_is_refused() {
    let fixture = Fixture::new("rollback");
    let client = fixture.client("staging");
    let older = fixture.folder.join("older-metadata");
    copy(&fixture.metadata(), &older);
    // The repository's versions are its signing time in seconds.
    std::thread::sleep(std::time::Duration::from_secs(1));
    fixture.publish(Version::new(0, 3, 0), &[]);
    assert_eq!(block(client.check()), Ok(Some(Version::new(0, 3, 0))));
    std::fs::remove_dir_all(fixture.metadata()).unwrap();
    copy(&older, &fixture.metadata());
    let refused = block(client.check()).unwrap_err();
    assert!(refused.to_lowercase().contains("version") || refused.to_lowercase().contains("older") || refused.contains("rollback"), "{refused}");
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
    }
}

/// The specification's section 5.3: a new root must be signed by a
/// threshold of the old root's keys and of its own. One below the old
/// threshold, and one signed by new keys alone, are refused; one signed
/// by both is accepted.
#[test]
fn a_root_is_rotated_only_by_a_threshold_of_old_and_new_keys() {
    let fixture = Fixture::new("root");
    let client = fixture.client("staging");
    assert!(block(client.check()).is_ok());
    let roles = |root: [&str; 3]| -> Vec<String> {
        let mut arguments = Vec::new();
        for key in root {
            arguments.extend([String::from("--root"), key.to_owned()]);
        }
        for role in ["targets", "snapshot", "timestamp"] {
            arguments.extend([format!("--{role}"), key(&fixture, role)]);
        }
        arguments
    };
    let new_root = fixture.metadata().join("2.root.json");
    let public = |name: &str| -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_neoteletext-release")).args(["public", &key(&fixture, name)]).output().unwrap();
        format!("public:{}", String::from_utf8(output.stdout).unwrap().trim())
    };
    // Below threshold: one of the root's keys signs.
    let one = key(&fixture, "root-1");
    let (two, three) = (public("root-2"), public("root-3"));
    let mut arguments = vec![String::from("root"), text(&new_root), String::from("2")];
    arguments.extend(roles([&one, &two, &three]));
    release(&arguments.iter().map(String::as_str).collect::<Vec<_>>());
    let refused = block(client.check()).unwrap_err();
    assert!(refused.contains("root"), "{refused}");
    // Replaced: three new keys sign a root of their own.
    for name in ["root-4", "root-5", "root-6"] {
        release(&["key", &text(&fixture.identity.join(format!("keys/{name}.pk8")))]);
    }
    let (four, five, six) = (key(&fixture, "root-4"), key(&fixture, "root-5"), key(&fixture, "root-6"));
    let mut arguments = vec![String::from("root"), text(&new_root), String::from("2")];
    arguments.extend(roles([&four, &five, &six]));
    release(&arguments.iter().map(String::as_str).collect::<Vec<_>>());
    assert!(block(client.check()).is_err(), "a root the old keys never signed");
    // Rotated: the new root signed by its keys and two of the old.
    let mut arguments = vec![String::from("root"), text(&new_root), String::from("2")];
    arguments.extend(roles([&four, &five, &six]));
    arguments.extend([String::from("--old-root"), key(&fixture, "root-1"), String::from("--old-root"), key(&fixture, "root-2")]);
    release(&arguments.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(block(client.check()), Ok(Some(VERSION)), "rotated");
}

/// Decision 91 (finding F-06): the updater keeps the highest root version
/// it has reached, so once it has reached root 2, a host that stops
/// serving `2.root.json` cannot roll it back to root 1's keys, which a
/// rotation retired.
#[test]
fn a_root_older_than_one_reached_is_refused() {
    let fixture = Fixture::new("root-floor");
    let client = fixture.client("staging");
    assert!(block(client.check()).is_ok());
    let mut arguments = vec![String::from("root"), text(&fixture.metadata().join("2.root.json")), String::from("2")];
    for name in ["root-1", "root-2"] {
        arguments.extend([String::from("--root"), key(&fixture, name)]);
    }
    let third = Command::new(env!("CARGO_BIN_EXE_neoteletext-release")).args(["public", &key(&fixture, "root-3")]).output().unwrap();
    arguments.extend([String::from("--root"), format!("public:{}", String::from_utf8(third.stdout).unwrap().trim())]);
    for role in ["targets", "snapshot", "timestamp"] {
        arguments.extend([format!("--{role}"), key(&fixture, role)]);
    }
    release(&arguments.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(block(client.check()), Ok(Some(VERSION)), "root 2 reached");
    std::fs::remove_file(fixture.metadata().join("2.root.json")).unwrap();
    let refused = block(client.check()).unwrap_err();
    assert!(refused.contains("older root"), "{refused}");
}

/// Windows's programs, each "signed" by Authenticode, and the release key
/// the test identity built in.
struct Authenticode {
    release: [u8; 32],
}

impl update::accept::Signer for Authenticode {
    fn release_key(&self) -> Option<&[u8; 32]> {
        Some(&self.release)
    }

    fn check(&self, _folder: &Path, _manifest: &update::manifest::Manifest) -> Result<(), String> {
        Ok(())
    }
}

/// Decision 92 (finding F-07): the release tool signs a Windows release's
/// manifest with the release key, the updater stages the signature with
/// the release, and the launcher's check verifies it, on any desktop: the
/// file format the three share.
#[test]
fn a_windows_release_is_staged_with_its_signed_manifest() {
    let fixture = Fixture::new("windows-manifest");
    let windows = Platform::WindowsX86_64;
    let version = Version::new(0, 3, 0);
    fixture.publish_for(windows, version, &[]);
    let client = Config { platform: windows, ..fixture.client("staging") };
    block(client.download(version)).unwrap();
    let staged = client.staging.join(version.to_string());
    assert!(staged.join(MANIFEST_SIGNATURE).is_file(), "the signature is staged");
    let release = update::from_hex::<32>(std::fs::read_to_string(fixture.identity.join("linux-release.pub")).unwrap().trim()).unwrap();
    assert_eq!(update::accept::accept(&staged, windows, &Authenticode { release }), Ok(version));
    let mut signature = std::fs::read(staged.join(MANIFEST_SIGNATURE)).unwrap();
    signature[0] ^= 1;
    std::fs::write(staged.join(MANIFEST_SIGNATURE), signature).unwrap();
    assert!(update::accept::accept(&staged, windows, &Authenticode { release }).is_err(), "a signature changed by one bit");
}

/// Finding F-24: the release tool's `check` reads the identity a release's
/// programs were built with (the launcher, the broker and the updater,
/// finding P14-2), and refuses one built with a test identity, whose test
/// keys anyone holding them could sign updates with, unless
/// `--test-identity` says it is a test.
#[test]
fn a_release_built_with_a_test_identity_is_refused_unless_a_test() {
    let folder = scratch("test-identity-check");
    let platform = Platform::this().unwrap();
    for program in ["neoteletext-launcher", MARKED_PROGRAM, "neoteletext-updater"] {
        let file = folder.join(platform.program_path(program));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, format!("{program} \u{1}neoteletext-identity\u{1}test\u{1} built for a test")).unwrap();
    }
    let said = release_fails(&["check", &text(&folder), platform.name()]);
    assert!(said.contains("test identity"), "{said}");
    let said = release_fails(&["check", &text(&folder), platform.name(), "--test-identity"]);
    assert!(!said.contains("test identity"), "a test may: {said}");
}

/// Finding F-49: one jump of the clock forward, put right later, does not
/// leave updates unavailable for good. The client's record of the latest
/// time it saw is dropped when it is more than a day ahead of now; a
/// record a little ahead is said as the clock being behind, apart from
/// other failures.
#[test]
fn a_clock_that_jumped_forward_does_not_stop_updates() {
    let fixture = Fixture::new("clock");
    let client = fixture.client("staging");
    assert!(block(client.check()).is_ok());
    let known = client.staging.join("metadata/latest_known_time.json");
    std::fs::write(&known, "\"2100-01-01T00:00:00Z\"").unwrap();
    assert_eq!(block(client.check()), Ok(Some(VERSION)), "a record decades ahead is dropped");
    let soon = jiff::Timestamp::now().checked_add(jiff::SignedDuration::from_hours(1)).unwrap();
    std::fs::write(&known, format!("\"{soon}\"")).unwrap();
    let refused = block(client.check()).unwrap_err();
    assert!(refused.contains("clock"), "{refused}");
}

/// The launcher-unchanged check (section 7): a launcher that differs from
/// the last launcher release's is refused unless the release says it is
/// one.
#[test]
fn a_changed_launcher_needs_a_launcher_release() {
    let folder = scratch("launcher-check");
    let platform = Platform::this().unwrap();
    let launcher = folder.join(platform.program_path("neoteletext-launcher"));
    std::fs::create_dir_all(launcher.parent().unwrap()).unwrap();
    std::fs::write(&launcher, "this release's launcher").unwrap();
    let last = folder.join("last-launcher");
    std::fs::write(&last, "an older launcher").unwrap();
    let said = release_fails(&["check", &text(&folder), platform.name(), "--last-launcher", &text(&last)]);
    assert!(said.contains("launcher differs"), "{said}");
    let said = release_fails(&["check", &text(&folder), platform.name(), "--last-launcher", &text(&last), "--launcher-release"]);
    assert!(!said.contains("launcher differs"), "a launcher release may change it: {said}");
    std::fs::write(&last, "this release's launcher").unwrap();
    let said = release_fails(&["check", &text(&folder), platform.name(), "--last-launcher", &text(&last)]);
    assert!(!said.contains("launcher differs"), "unchanged: {said}");
}

/// The fault child's variable: the fixture's folder and port it downloads
/// from.
const CHILD: &str = "UPDATES_TEST_FAULT_CHILD";

/// Not a test of its own: a download a fault test runs in a process of
/// its own, ended at its fault point.
#[test]
fn fault_child() {
    let Some(given) = std::env::var_os(CHILD) else { return };
    let given = given.into_string().unwrap();
    let (folder, port) = given.rsplit_once('|').unwrap();
    let folder = PathBuf::from(folder);
    let identity = folder.join("identity");
    let tls_root = std::fs::read(identity.join("tls-root.der")).unwrap();
    let port: u16 = port.parse().unwrap();
    connector::serve();
    let client = Config {
        https: Https::new("localhost", port, Some(&tls_root), None).unwrap().allowing_this_computer(),
        host: String::from("localhost"),
        port,
        root: std::fs::read(identity.join("root.json")).unwrap(),
        staging: folder.join("staging"),
        platform: Platform::this().unwrap(),
    };
    let _ = block(client.download(VERSION));
}

/// Section 13, "every step killed" and "writes cut short": the updater
/// ended after each file it writes, with a file written half, and before
/// and after its rename; the next download finishes the staging, and a
/// staged version is only ever whole.
#[cfg(debug_assertions)]
#[test]
fn the_updater_killed_at_every_step_still_stages_whole() {
    let fixture = Fixture::new("faults");
    let files = Platform::this().unwrap().files().into_iter().filter(|file| file.required).count();
    let mut points: Vec<String> = (0..files).map(|index| format!("download-file-written:{index}")).collect();
    points.extend(["download-truncated", "stage-before-rename", "stage-renamed"].map(String::from));
    for point in points {
        let client = fixture.client("staging");
        let _ = std::fs::remove_dir_all(&client.staging);
        std::fs::create_dir_all(&client.staging).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fault_child", "--nocapture", "--test-threads=1"])
            .env(CHILD, format!("{}|{}", text(&fixture.folder), fixture.port))
            .env(update::fault::VARIABLE, &point)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(update::fault::EXIT_CODE), "{point}: ended at its fault point");
        let staged = client.staging.join(VERSION.to_string());
        if staged.exists() {
            assert!(update::accept::complete(&staged, client.platform).is_ok(), "{point}: a staged version is whole");
        }
        block(client.download(VERSION)).unwrap_or_else(|error| panic!("{point}: {error}"));
        assert!(update::accept::complete(&staged, client.platform).is_ok(), "{point}: staged whole after");
    }
}

/// TODO-1996: the host chooses its port and holds it from the start, on
/// every address `localhost` has, and names it; nothing finds a free port
/// and lets it go first.
#[test]
fn the_host_holds_the_port_it_names_on_every_address() {
    let folder = scratch("held-port");
    let identity = folder.join("identity");
    release(&["test-identity", &text(&identity), "--host", "localhost", "--port", "0"]);
    let (_host, port) = serve(&folder, &identity);
    assert_ne!(port, 0);
    for address in std::net::ToSocketAddrs::to_socket_addrs(&("localhost", port)).unwrap() {
        std::net::TcpStream::connect(address).unwrap_or_else(|error| panic!("{address}: {error}"));
    }
}
