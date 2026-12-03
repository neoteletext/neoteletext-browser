//! The launcher's copy of a staged release refuses a manifest not worth
//! copying from before it writes anything, and leaves nothing behind when
//! it refuses (TODO-7596, finding P06-3 of the security review of
//! 3 December 2026).

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test")]

use std::fs;
use std::path::{Path, PathBuf};

use ring::signature::{Ed25519KeyPair, KeyPair as _};
use update::accept::{LinuxSigner, Signer, copy_release};
use update::manifest::{Entry, MAX_FILE_BYTES, MAX_RELEASE_BYTES, Manifest};
use update::platform::{MANIFEST, MANIFEST_SIGNATURE, Platform, SIGNATURE_SUFFIX};
use update::signature::SIGNATURE_BYTES;
use update::version::Version;

/// The version every test stages.
const STAGED: Version = Version::new(0, 3, 0);

/// A new, empty folder of the test's own.
fn scratch(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("update-copy-{name}"));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// The test key: RFC 8032 section 7.1's first test secret key.
fn test_pair() -> Ed25519KeyPair {
    let seed = update::from_hex::<32>("9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60").unwrap();
    let public = update::from_hex::<32>("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a").unwrap();
    Ed25519KeyPair::from_seed_and_public_key(&seed, &public).unwrap()
}

/// The Linux signer that pins `pair`'s public key.
fn linux_signer(pair: &Ed25519KeyPair) -> LinuxSigner {
    LinuxSigner { key: Some(pair.public_key().as_ref().try_into().unwrap()) }
}

/// A complete Linux release of [`STAGED`] in `folder`, every file and the
/// manifest signed by `pair`.
fn linux_release(folder: &Path, pair: &Ed25519KeyPair) {
    let platform = Platform::LinuxX86_64;
    fs::create_dir_all(folder).unwrap();
    let mut entries = Vec::new();
    for file in platform.files().into_iter().filter(|file| !file.path.ends_with(SIGNATURE_SUFFIX)) {
        let bytes = format!("{} of {STAGED}", file.path).into_bytes();
        let path = folder.join(&file.path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &bytes).unwrap();
        let signature = pair.sign(&bytes);
        let signature_path = format!("{}{SIGNATURE_SUFFIX}", file.path);
        fs::write(folder.join(&signature_path), signature.as_ref()).unwrap();
        entries.push(Entry { path: file.path, length: u64::try_from(bytes.len()).unwrap(), sha256: update::sha256(&bytes) });
        entries.push(Entry { path: signature_path, length: u64::try_from(SIGNATURE_BYTES).unwrap(), sha256: update::sha256(signature.as_ref()) });
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    let manifest = Manifest { version: STAGED, platform, files: entries }.to_text();
    fs::write(folder.join(MANIFEST), &manifest).unwrap();
    fs::write(folder.join(MANIFEST_SIGNATURE), pair.sign(manifest.as_bytes()).as_ref()).unwrap();
}

/// A signer for a platform whose manifest is not signed: it pins no
/// release key and is never asked to check a folder by the copy.
struct NoKey;

impl Signer for NoKey {
    fn release_key(&self) -> Option<&[u8; 32]> {
        None
    }

    fn check(&self, _folder: &Path, _manifest: &Manifest) -> Result<(), String> {
        Err(String::from("the copy asks no signer to check a folder"))
    }
}

/// Finding P06-3, step 1: where the manifest is signed, a manifest whose
/// signature is not the release key's is refused before a file is copied,
/// and no folder is left where the copy was to be.
#[test]
fn a_manifest_not_signed_by_the_release_key_is_refused_before_anything_is_copied() {
    let root = scratch("unsigned");
    let pair = test_pair();
    let staged = root.join("staged");
    linux_release(&staged, &pair);
    fs::write(staged.join(MANIFEST_SIGNATURE), [0_u8; SIGNATURE_BYTES]).unwrap();
    let copy = root.join("copy");
    let refused = copy_release(&staged, &copy, Platform::LinuxX86_64, &linux_signer(&pair)).expect_err("the manifest's signature is not the key's");
    assert!(refused.contains("not signed by the release key"), "{refused}");
    assert!(fs::symlink_metadata(&copy).is_err(), "nothing was copied");

    fs::remove_file(staged.join(MANIFEST_SIGNATURE)).unwrap();
    let refused = copy_release(&staged, &copy, Platform::LinuxX86_64, &linux_signer(&pair)).expect_err("the manifest has no signature");
    assert!(refused.contains(MANIFEST_SIGNATURE), "{refused}");
    assert!(fs::symlink_metadata(&copy).is_err(), "nothing was copied");

    linux_release(&staged, &pair);
    let refused = copy_release(&staged, &copy, Platform::LinuxX86_64, &LinuxSigner { key: None }).expect_err("a build with no release key accepts nothing");
    assert!(refused.contains("no release key"), "{refused}");
    assert!(fs::symlink_metadata(&copy).is_err(), "nothing was copied");
    fs::remove_dir_all(&root).unwrap();
}

/// Finding P06-3, step 3: a copy that fails after it began is removed
/// before the refusal is returned, and a genuine release is still copied.
#[test]
fn a_copy_that_fails_part_way_leaves_nothing() {
    let root = scratch("part-way");
    let pair = test_pair();
    let signer = linux_signer(&pair);
    let staged = root.join("staged");
    linux_release(&staged, &pair);
    let copy = root.join("copy");
    copy_release(&staged, &copy, Platform::LinuxX86_64, &signer).unwrap();
    assert_eq!(update::accept::accept(&copy, Platform::LinuxX86_64, &signer), Ok(STAGED), "a genuine release is copied whole");
    fs::remove_dir_all(&copy).unwrap();

    // The last file the manifest names, so every file before it is copied
    // before the copy fails.
    let last = Platform::LinuxX86_64.files().into_iter().map(|file| file.path).max().unwrap();
    fs::remove_file(staged.join(&last)).unwrap();
    let refused = copy_release(&staged, &copy, Platform::LinuxX86_64, &signer).expect_err("a file the manifest names is missing");
    assert!(refused.contains(&last), "{refused}");
    assert!(fs::symlink_metadata(&copy).is_err(), "the partial copy is removed");
    fs::remove_dir_all(&root).unwrap();
}

/// Finding P06-3, step 2: where the manifest is not signed (macOS), a
/// manifest whose lengths total more than a release may hold is refused
/// before a file is copied. The staged files are sparse, as a compromised
/// updater would make them, so the test writes nothing of their length.
#[test]
fn an_unsigned_manifest_naming_more_than_a_release_is_refused_before_anything_is_copied() {
    let root = scratch("too-large");
    let platform = Platform::MacosArm64;
    let staged = root.join("staged");
    let mut entries = Vec::new();
    for file in platform.files().into_iter().filter(|file| file.required) {
        let path = staged.join(&file.path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::File::create(&path).unwrap().set_len(MAX_FILE_BYTES).unwrap();
        entries.push(Entry { path: file.path, length: MAX_FILE_BYTES, sha256: [0; 32] });
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    let manifest = Manifest { version: STAGED, platform, files: entries };
    assert!(manifest.total_bytes() > MAX_RELEASE_BYTES, "the test's manifest is over the bound");
    fs::write(staged.join(MANIFEST), manifest.to_text()).unwrap();
    let copy = root.join("copy");
    let refused = copy_release(&staged, &copy, platform, &NoKey).expect_err("more than a release may hold");
    assert!(refused.contains("more than"), "{refused}");
    assert!(fs::symlink_metadata(&copy).is_err(), "nothing was copied");
    fs::remove_dir_all(&root).unwrap();
}
