//! The Update Framework's client: the repository loaded and verified with
//! `tough`, and the newest version it names for this platform.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: the updater's staging folder (DEC-7471 item 1)")]

use std::borrow::Cow;
use std::path::PathBuf;

use tough::schema::{Root, Signed};
use tough::{IntoVec as _, Limits, Repository, RepositoryLoader, TargetName};
use update::files;
use update::manifest::MAX_MANIFEST;
use update::platform::{MANIFEST, Platform};
use update::version::Version;

use crate::transport::{Folder, asked_of};
use crate::{COMPRESSED, Https};

/// The updater's own folder in the staging folder, kept between runs: The
/// Update Framework's trusted metadata (its datastore, which holds the
/// newest root and the versions seen, so the host cannot roll them back)
/// and the time of the last successful check.
pub const METADATA: &str = update::layout::UPDATER_METADATA;
/// The file in it holding the last successful check's time; the launcher
/// keeps only the names `update::layout` lists there.
pub(super) const CHECKED: &str = update::layout::UPDATER_CHECKED;
/// The longest that file is: a time in decimal seconds.
const MAX_CHECKED: usize = 24;
/// The file in it holding the highest root version reached (decision 91).
const ROOT_VERSION: &str = update::layout::UPDATER_ROOT_VERSION;
/// The longest that file is: a root version, at most `u64::MAX`'s 20
/// decimal digits, and its line's end.
const MAX_ROOT_VERSION: usize = 21;
/// The file in it holding the newest root the last check reached, which
/// `tough` writes there (The Update Framework's specification, step 5.3.8:
/// "persist root metadata ... as `FILENAME.EXT` (e.g. `root.json`)"; `tough`
/// 0.24.0 `src/lib.rs`, `load_root`). The launcher keeps it, as a test
/// asserts, and each check starts from it when it may (DEC-7609).
const STORED_ROOT: &str = "root.json";
/// How far ahead of the clock `tough`'s record of the latest time it saw
/// may be and still be kept (finding F-49): a computer's clock put right
/// by up to a day is the clock being behind, said as such until it
/// catches up; a record further ahead was made by a clock that was wrong,
/// and is dropped, so one jump forward does not stop updates for good.
/// The protection it gave, against the clock set back to make expired
/// metadata current, needs a clock set back by more than a day and a
/// host serving that old metadata, and the launcher's pinned signer still
/// stands behind it (section 5 of the design).
const CLOCK_STEP_ALLOWED_SECONDS: i64 = 24 * 60 * 60;
/// How many times a release file that fails its checks is fetched before
/// the download waits for the next check (section 3.1, step 2).
pub const MAX_ATTEMPTS: u32 = 3;
/// The limits on metadata: `tough`'s own, which bound each role's file
/// to 1 MiB (root, timestamp, snapshot) and 10 MiB (targets), and the
/// root rotations read at a time.
fn limits() -> Limits {
    Limits::default()
}

/// What the updater works with.
#[derive(Debug)]
pub struct Config {
    /// The update host's transport.
    pub https: Https,
    /// The host and port, for the repository's addresses.
    pub host: String,
    /// The port.
    pub port: u16,
    /// The first trusted root metadata, built in.
    pub root: Vec<u8>,
    /// The staging folder, the one place it writes.
    pub staging: PathBuf,
    /// This platform.
    pub platform: Platform,
}

/// The address of one of the repository's two folders on the update
/// host, which the update library joins each file's name to.
///
/// # Errors
/// When the host and port make no address.
pub fn folder_address(host: &str, port: u16, folder: Folder) -> Result<url::Url, String> {
    url::Url::parse(&format!("https://{host}:{port}/{}/", folder.name())).map_err(|error| error.to_string())
}

/// What the update host is asked for a file named `name` in `folder`,
/// for a fuzz target and a test (rdm TODO-7439; TODO-7390 step 5 item 4):
/// the name is held to what the update library takes as a release file's
/// name when the folder is the release files', joined to the folder's
/// address, and given to the transport's own check of an address
/// ([`asked_of`]). The update library escapes a name before it joins it,
/// by a function it keeps to itself; here the name is joined as it
/// stands, which is the harder case for the transport's check: whatever
/// the name, the answer is a refusal or a path of the update host.
///
/// # Errors
/// Why nothing is asked: the name is no release file's name, it makes no
/// address, or the transport refuses the address made.
pub fn asked_for(host: &str, port: u16, folder: Folder, name: &str) -> Result<(String, Folder), String> {
    if folder == Folder::Targets {
        TargetName::new(name).map_err(|error| error.to_string())?;
    }
    let address = folder_address(host, port, folder)?.join(name).map_err(|error| error.to_string())?;
    asked_of(host, port, &address).map_err(String::from)
}

/// The target name of a release file.
#[must_use]
pub fn target_name(version: Version, platform: Platform, path: &str) -> String {
    format!("{version}/{platform}/{path}{COMPRESSED}")
}

/// Seconds since 1970, now.
#[must_use]
pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().and_then(|since| i64::try_from(since.as_secs()).ok()).unwrap_or(0)
}

impl Config {
    pub(super) fn metadata(&self) -> PathBuf {
        self.staging.join(METADATA)
    }

    /// The last successful check's time, if one was made.
    #[must_use]
    pub fn last_success(&self) -> Option<i64> {
        let bytes = files::read_bounded(&self.metadata().join(CHECKED), MAX_CHECKED).ok()?;
        std::str::from_utf8(&bytes).ok()?.trim_end().parse().ok()
    }

    /// The highest root version reached, if one was recorded.
    fn root_floor(&self) -> Option<u64> {
        let bytes = files::read_bounded(&self.metadata().join(ROOT_VERSION), MAX_ROOT_VERSION).ok()?;
        std::str::from_utf8(&bytes).ok()?.strip_suffix('\n')?.parse().ok()
    }

    /// Loads and verifies the repository: The Update Framework's client
    /// workflow (its specification's section 5: root rotation, then the
    /// timestamp, snapshot and targets, each signed by its role's keys to
    /// threshold, unexpired, and never older than the versions kept). The
    /// chain of roots starts from the root stored at the last check when
    /// the chain from the built-in root leads to it, else from the
    /// built-in root (`Config::starting_root`, DEC-7609), and a root
    /// older than the highest one reached before is refused: a host that
    /// stops serving the newer roots cannot take the updater back to keys
    /// a rotation retired (decision 91).
    pub(super) async fn load(&self) -> Result<Repository, String> {
        std::fs::create_dir_all(self.metadata()).map_err(|error| format!("{}: {error}", self.metadata().display()))?;
        let base = |folder: Folder| folder_address(&self.host, self.port, folder);
        let start = self.starting_root();
        let loader = || {
            Ok::<_, String>(
                RepositoryLoader::new(&start, base(Folder::Metadata)?, base(Folder::Targets)?)
                    .transport(self.https.clone())
                    .datastore(self.metadata())
                    .limits(limits()),
            )
        };
        let repository = match loader()?.load().await {
            Err(tough::error::Error::SystemTimeSteppedBackward { sys_time, latest_known_time, .. }) => {
                let ahead = latest_known_time.as_second().saturating_sub(sys_time.as_second());
                if ahead <= CLOCK_STEP_ALLOWED_SECONDS {
                    return Err(format!(
                        "this computer's clock ({sys_time}) is behind the time of an earlier check ({latest_known_time}); updates resume when it is right"
                    ));
                }
                let known = self.metadata().join(update::layout::UPDATER_KNOWN_TIME);
                eprintln!("neoteletext-updater: the time recorded at an earlier check ({latest_known_time}) is ahead of the clock by more than a day, and is forgotten");
                std::fs::remove_file(&known).map_err(|error| format!("{}: {error}", known.display()))?;
                loader()?.load().await
            }
            other => other,
        }
        .map_err(|error| format!("the update repository is refused: {}", chain(&error)))?;
        let reached = repository.root().signed.version.get();
        match self.root_floor() {
            Some(floor) if reached < floor => {
                return Err(format!("the update repository is refused: the update host offered an older root (version {reached}, after {floor})"));
            }
            Some(floor) if reached == floor => {}
            _ => files::write_atomically(&self.metadata().join(ROOT_VERSION), format!("{reached}\n").as_bytes())
                .map_err(|error| format!("{ROOT_VERSION}: {error}"))?,
        }
        Ok(repository)
    }

    /// The root this check's chain of roots starts from (DEC-7609 item 1):
    /// the root stored at the last check, when the chain of signed roots
    /// from the built-in root leads to it and its version is at least the
    /// built-in root's and the floor of decision 91 (REQ-3408); otherwise
    /// the built-in root, as before, with the reason said.
    ///
    /// The Update Framework's specification loads the trusted root from
    /// the client's own storage at each update (its section 5.2, the root
    /// having been persisted at step 5.3.8). Starting from the built-in
    /// root instead had `tough` compare the final root's timestamp and
    /// snapshot keys with the built-in root's (`tough` 0.24.0 `src/lib.rs`,
    /// `load_root`), so after a rotation of either key it forgot the stored
    /// timestamp and snapshot at every check, not once on the rotation as
    /// step 5.3.11 means, and with them the versions that refuse a rollback
    /// of either (finding P06-2 of the security review of 3 December 2026).
    /// The stored root is a starting point only as the chain from the
    /// built-in root reaches it, so a root written by anything else, or one
    /// older than a root already reached, never is.
    fn starting_root(&self) -> Cow<'_, [u8]> {
        let built_in = Cow::Borrowed(self.root.as_slice());
        let stored = match files::read_regular(&self.metadata().join(STORED_ROOT), limits().max_root_size) {
            Ok(stored) => stored,
            // The first check, or a staging folder emptied: nothing to say.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return built_in,
            Err(error) => {
                eprintln!("neoteletext-updater: the stored root cannot be read ({error}); this check starts from the built-in root");
                return built_in;
            }
        };
        match self.chain_leads_to(&stored) {
            Ok(()) => Cow::Owned(stored),
            Err(why) => {
                eprintln!("neoteletext-updater: the stored root is not used ({why}); this check starts from the built-in root");
                built_in
            }
        }
    }

    /// Whether `stored` is the root the chain of signed roots reaches from
    /// the built-in root at `stored`'s version, that version being at least
    /// the built-in root's and the floor's (DEC-7609 item 1). Each next
    /// root is fetched from the update host as `tough` fetches it, within
    /// `tough`'s bounds on a root's size and on the roots read at a time,
    /// and checked as the specification's steps 5.3.4 and 5.3.5 check it:
    /// signed to threshold by the root before it and by its own keys, and
    /// exactly one version on. The roots between are fetched again rather
    /// than kept: the launcher keeps only the files `update::layout` lists
    /// in the updater's folder, and these are the requests the check made
    /// anyway when it started from the built-in root.
    ///
    /// # Errors
    /// Why it is not.
    fn chain_leads_to(&self, stored: &[u8]) -> Result<(), String> {
        let stored: Signed<Root> = serde_json::from_slice(stored).map_err(|error| format!("unreadable: {error}"))?;
        let mut trusted: Signed<Root> = serde_json::from_slice(&self.root).map_err(|error| format!("the built-in root is unreadable: {error}"))?;
        let wanted = stored.signed.version.get();
        let built_in = trusted.signed.version.get();
        if wanted < built_in {
            return Err(format!("its version, {wanted}, is below the built-in root's, {built_in}"));
        }
        if let Some(floor) = self.root_floor().filter(|&floor| wanted < floor) {
            return Err(format!("its version, {wanted}, is below the highest reached, {floor}"));
        }
        if wanted.saturating_sub(built_in) > limits().max_root_updates {
            return Err(format!("its version, {wanted}, is more roots past the built-in root's than are read at a time"));
        }
        let max_root = usize::try_from(limits().max_root_size).unwrap_or(usize::MAX);
        while trusted.signed.version.get() < wanted {
            let next_version = trusted.signed.version.get().saturating_add(1);
            let name = format!("{next_version}.root.json");
            let (path, _) = asked_for(&self.host, self.port, Folder::Metadata, &name)?;
            let bytes = self.https.get(&path, max_root)?.ok_or_else(|| format!("the update host has no {name}"))?;
            let next: Signed<Root> = serde_json::from_slice(&bytes).map_err(|error| format!("{name}: {error}"))?;
            trusted.signed.verify_role(&next).map_err(|error| format!("{name} is not signed by the root before it: {error}"))?;
            next.signed.verify_role(&next).map_err(|error| format!("{name} is not signed by its own keys: {error}"))?;
            if next.signed.version.get() != next_version {
                return Err(format!("{name} says it is version {}", next.signed.version));
            }
            trusted = next;
        }
        if trusted == stored { Ok(()) } else { Err(format!("it is not the root {wanted} the chain from the built-in root reaches")) }
    }

    /// The newest version the repository names for this platform.
    ///
    /// # Errors
    /// When the repository cannot be loaded or verified.
    pub async fn check(&self) -> Result<Option<Version>, String> {
        let repository = self.load().await?;
        let latest = newest(&repository, self.platform);
        self.record_success(now());
        Ok(latest)
    }

    /// One release file, verified by The Update Framework (its length and
    /// hashes in the targets metadata) and decompressed to exactly
    /// `length` bytes, or, for the manifest, which says the others'
    /// lengths, to at most its bound.
    pub(super) async fn fetch(&self, repository: &Repository, version: Version, path: &str, length: Option<u64>) -> Result<Vec<u8>, String> {
        let name = TargetName::new(target_name(version, self.platform, path)).map_err(|error| error.to_string())?;
        let decompressed = length.map_or(MAX_MANIFEST, |length| usize::try_from(length).unwrap_or(usize::MAX));
        self.https.expect_target(update::gzip::max_compressed(decompressed));
        let stream = repository.read_target(&name).await.map_err(|error| chain(&error))?.ok_or_else(|| format!("the repository names no {}", name.raw()))?;
        let compressed = stream.into_vec().await.map_err(|error| chain(&error))?;
        match length {
            Some(length) => {
                let length = usize::try_from(length).map_err(|_| String::from("too long"))?;
                update::gzip::decompress(&compressed, length)
            }
            None => update::gzip::decompress_at_most(&compressed, MAX_MANIFEST),
        }
        .map_err(|refused| format!("{path}: {refused}"))
    }
}

/// The newest version whose manifest the repository names for `platform`.
#[must_use]
pub fn newest(repository: &Repository, platform: Platform) -> Option<Version> {
    let suffix = format!("/{platform}/{MANIFEST}{COMPRESSED}");
    repository.targets().signed.targets.keys().filter_map(|name| name.raw().strip_suffix(&suffix).and_then(Version::parse)).max()
}

/// An error and its causes, in words.
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The transport's bound on metadata is `tough`'s largest.
    #[test]
    fn the_metadata_bound_is_toughs() {
        let limits = limits();
        assert_eq!(Some(crate::transport::MAX_METADATA), usize::try_from(limits.max_targets_size).ok());
        assert!(limits.max_root_size <= limits.max_targets_size && limits.max_timestamp_size <= limits.max_targets_size);
    }

    /// DEC-7609: the stored root each check starts from is one of the files
    /// the launcher keeps in the updater's folder, so it lasts from one
    /// check to the next.
    #[test]
    fn the_stored_root_is_kept_between_checks() {
        assert!(update::layout::UPDATER_METADATA_FILES.contains(&STORED_ROOT));
    }

    /// rdm TODO-7439: a file's name joined to the repository's folders is
    /// refused or asks only the update host, in the folder it was joined
    /// to or not at all: a name that climbs out, names another host or
    /// is an address of its own asks nothing elsewhere.
    #[test]
    fn a_files_name_joined_to_a_folder_asks_only_the_update_host() {
        let asked = |folder, name: &str| asked_for("updates.example", 443, folder, name);
        assert_eq!(asked(Folder::Targets, "1.2.3/linux/neoteletext.gz"), Ok((String::from("/targets/1.2.3/linux/neoteletext.gz"), Folder::Targets)));
        assert_eq!(asked(Folder::Metadata, "3.root.json"), Ok((String::from("/metadata/3.root.json"), Folder::Metadata)));
        for name in ["../metadata/1.root.json", "/etc/passwd", "//elsewhere.example/targets/a", "https://elsewhere.example/targets/a", "..", ""] {
            for folder in [Folder::Targets, Folder::Metadata] {
                match asked(folder, name) {
                    Err(_) => {}
                    Ok((path, _)) => assert!(path.starts_with("/targets/") || path.starts_with("/metadata/"), "{name:?} asked {path:?}"),
                }
            }
        }
        assert!(asked(Folder::Targets, "//elsewhere.example/targets/a").is_err());
        assert!(asked(Folder::Metadata, "https://elsewhere.example/metadata/a").is_err());
    }
}
