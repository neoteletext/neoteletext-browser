//! DEC-7609 item 3 (finding P06-2 of the security review of 3 December
//! 2026, TODO-7596): after the update host rotates its timestamp key, the
//! updater keeps its record of the newest timestamp it has seen, so a
//! timestamp older than that one, though validly signed by the new key and
//! unexpired, is refused (The Update Framework's specification, step
//! 5.4.3.1). The updater used to start every check from its built-in root,
//! whose timestamp key differs from the rotated root's, so `tough` forgot
//! the stored timestamp at every check after the rotation (step 5.3.11 run
//! at every check instead of once) and accepted the older one.
//!
//! A file of its own, with the few helpers it needs, so that it can be
//! copied onto the code before the change and seen to fail there.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]
#![allow(clippy::unwrap_used, clippy::panic, reason = "a test")]

mod connector;

use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use update::platform::{BUNDLE, CHOOSER_BUNDLE, Family, MARKED_PROGRAM, PROGRAMS, Platform};
use update::version::Version;
use updater::{Config, Https};

/// The release the repository names throughout.
const VERSION: Version = Version::new(0, 2, 0);
/// How long to wait between two signings: the release tool numbers each
/// role's version by its signing time in whole seconds (`repo.rs`,
/// `version_now`), so two signings a second apart make two versions.
const ONE_VERSION_LATER: std::time::Duration = std::time::Duration::from_secs(1);

fn release(arguments: &[&str]) {
    let output = Command::new(env!("CARGO_BIN_EXE_neoteletext-release")).args(arguments).output().unwrap();
    assert!(output.status.success(), "neoteletext-release {arguments:?}: {}", String::from_utf8_lossy(&output.stderr));
}

fn text(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

/// The test host, ended when dropped.
struct Host(Child);

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The test host serving `repository` on a port it chooses and holds from
/// the start (TODO-1996), and that port.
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

/// A key of the test identity, as the release tool names one.
fn key(identity: &Path, name: &str) -> String {
    format!("file:{}", text(&identity.join(format!("keys/{name}.pk8"))))
}

/// A key's public half, as the release tool names one that does not sign.
fn public(identity: &Path, name: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_neoteletext-release")).args(["public", &key(identity, name)]).output().unwrap();
    format!("public:{}", String::from_utf8(output.stdout).unwrap().trim())
}

/// Lays out, signs and lists `VERSION` for this platform, and returns the
/// folder of its release files, ready to publish.
fn release_files(folder: &Path, identity: &Path) -> PathBuf {
    let platform = Platform::this().unwrap();
    let programs = folder.join("programs");
    std::fs::create_dir_all(&programs).unwrap();
    for program in PROGRAMS {
        let mut bytes = format!("{program} {VERSION}");
        if program == MARKED_PROGRAM {
            bytes.push_str(&update::version_mark!("VERSION").replace("VERSION", &VERSION.to_string()));
        }
        std::fs::write(programs.join(platform.program_file(program)), bytes).unwrap();
    }
    let built = folder.join("built");
    release(&["layout", platform.name(), &VERSION.to_string(), &text(&programs), &text(&built)]);
    match platform.family() {
        Family::Linux => release(&["sign-linux", &text(&built), &VERSION.to_string(), &key(identity, "linux-release")]),
        Family::Macos => {
            // The bundle's seals, which codesign writes; the updater checks
            // only the manifest's hashes.
            for seal in [
                built.join(BUNDLE).join(CHOOSER_BUNDLE).join("Contents/_CodeSignature/CodeResources"),
                built.join(BUNDLE).join("Contents/_CodeSignature/CodeResources"),
            ] {
                std::fs::create_dir_all(seal.parent().unwrap()).unwrap();
                std::fs::write(seal, "<plist/>").unwrap();
            }
            release(&["manifest", &text(&built), platform.name(), &VERSION.to_string()]);
        }
        Family::Windows => release(&["sign-windows", &text(&built), &VERSION.to_string(), &key(identity, "linux-release")]),
    }
    let targets = folder.join("targets");
    release(&["targets", &text(&built), platform.name(), &text(&targets)]);
    targets
}

/// Publishes the release files in `targets` to `repository` under the root
/// at `root`, the timestamp signed by the key named `timestamp`.
fn publish(repository: &Path, root: &Path, targets: &Path, identity: &Path, timestamp: &str) {
    release(&[
        "publish",
        &text(repository),
        &text(root),
        &text(targets),
        "--targets",
        &key(identity, "targets"),
        "--snapshot",
        &key(identity, "snapshot"),
        "--timestamp",
        &key(identity, timestamp),
    ]);
}

/// The version a timestamp's metadata says.
fn timestamp_version(bytes: &[u8]) -> u64 {
    let metadata: serde_json::Value = serde_json::from_slice(bytes).unwrap();
    metadata.get("signed").and_then(|signed| signed.get("version")).and_then(serde_json::Value::as_u64).unwrap()
}

fn block<T>(future: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(future)
}

/// DEC-7609 item 3: the timestamp key is rotated by root 2, the updater
/// checks twice after the rotation, and then the host serves again the
/// first timestamp signed by the new key, older than the one the second
/// check saw. The check refuses it as a rollback of the timestamp.
#[test]
fn an_older_timestamp_is_refused_after_the_timestamp_key_is_rotated() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("timestamp-rotation");
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    // The identity's port is the host's, which it chooses once it has the
    // identity's certificate.
    let identity = folder.join("identity");
    release(&["test-identity", &text(&identity), "--host", "localhost", "--port", "0"]);
    let repository = folder.join("repository");
    let metadata = repository.join("metadata");
    let (_host, port) = serve(&repository, &identity);
    std::fs::write(identity.join("port"), format!("{port}\n")).unwrap();
    let built_in_root = identity.join("root.json");
    let targets = release_files(&folder, &identity);
    publish(&repository, &built_in_root, &targets, &identity, "timestamp");

    let tls_root = std::fs::read(identity.join("tls-root.der")).unwrap();
    let staging = folder.join("staging");
    std::fs::create_dir_all(&staging).unwrap();
    connector::serve();
    let client = Config {
        https: Https::new("localhost", port, Some(&tls_root), None).unwrap().allowing_this_computer(),
        host: String::from("localhost"),
        port,
        root: std::fs::read(&built_in_root).unwrap(),
        staging,
        platform: Platform::this().unwrap(),
    };
    assert_eq!(block(client.check()), Ok(Some(VERSION)), "before the rotation");

    // Root 2 names a new timestamp key; the root keys stay, two of the three
    // signing it, which meets both the old root's threshold and its own.
    release(&["key", &text(&identity.join("keys/timestamp-2.pk8"))]);
    let rotated_root = folder.join("root-2.json");
    release(&[
        "root",
        &text(&rotated_root),
        "2",
        "--root",
        &key(&identity, "root-1"),
        "--root",
        &key(&identity, "root-2"),
        "--root",
        &public(&identity, "root-3"),
        "--targets",
        &key(&identity, "targets"),
        "--snapshot",
        &key(&identity, "snapshot"),
        "--timestamp",
        &key(&identity, "timestamp-2"),
    ]);
    std::fs::copy(&rotated_root, metadata.join("2.root.json")).unwrap();
    // The release tool reads the repository before it signs again, and the
    // current timestamp is the old key's, which root 2 no longer trusts: the
    // repository is published afresh under root 2, as after a rotation.
    std::thread::sleep(ONE_VERSION_LATER);
    std::fs::remove_file(metadata.join("timestamp.json")).unwrap();
    publish(&repository, &rotated_root, &targets, &identity, "timestamp-2");
    let first_after_rotation = std::fs::read(metadata.join("timestamp.json")).unwrap();
    assert_eq!(block(client.check()), Ok(Some(VERSION)), "the first check after the rotation");

    // A day's new timestamp (section 9.3 of the design), seen by a second check.
    std::thread::sleep(ONE_VERSION_LATER);
    release(&["timestamp", &text(&repository), &text(&rotated_root), "--timestamp", &key(&identity, "timestamp-2")]);
    let newest_seen = std::fs::read(metadata.join("timestamp.json")).unwrap();
    assert_eq!(block(client.check()), Ok(Some(VERSION)), "the second check after the rotation");

    let (older, newer) = (timestamp_version(&first_after_rotation), timestamp_version(&newest_seen));
    assert!(older < newer, "the timestamp served again ({older}) is older than the one seen ({newer})");
    std::fs::write(metadata.join("timestamp.json"), &first_after_rotation).unwrap();
    let refused = match block(client.check()) {
        Ok(found) => panic!("timestamp {older}, older than timestamp {newer} already seen, was accepted after the key rotation: {found:?}"),
        Err(refused) => refused,
    };
    let rollback = format!("Found version {older} of timestamp metadata when we had previously fetched version {newer}");
    assert!(refused.contains(&rollback), "{refused}");
}
