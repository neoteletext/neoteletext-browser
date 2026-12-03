//! A page file's script is read for the trusted core only from the file or
//! folder its grant was taken of, and only when it is a script (finding
//! P05-2 of the security review of 3 December 2026, TODO-7595 section 1;
//! REQ-1698 item 1, REQ-3286, decision 88). Before, the broker checked only
//! that a grant stood at the path: a folder deleted and made again, or a
//! stick mounted later at a grant's path, still served its scripts, and any
//! `.js` file there was read whatever it held.

#![cfg(unix)]
#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]

use std::fs;
use std::path::{Path, PathBuf};

use neoteletext::source::{Opened, Places, Refusal, SCRIPT_OPENING, read_script};

/// A script as a channel writes one: its manifest first.
const SCRIPT: &[u8] = b"/*! nt {\"api\":1} */\n";
const PAGE: &[u8] = b"PN,10000\nJS,own.js\nOL,1,PAGE\n";

/// A folder of the test's own, empty, at a path with no link in it.
fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().canonicalize().unwrap().join(format!("neoteletext-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

/// A channel's folder at `folder`: a page file naming its script, and the
/// script.
fn channel(folder: &Path) {
    fs::create_dir_all(folder).unwrap();
    fs::write(folder.join("101.tti"), PAGE).unwrap();
    fs::write(folder.join("own.js"), SCRIPT).unwrap();
}

#[test]
fn a_script_is_not_read_through_a_grant_of_another_file_or_folder() {
    let root = scratch("script-grant");
    let folder = root.join("channel");
    channel(&folder);
    let page = folder.join("101.tti");
    let places = Places::new(None, Vec::new());
    let identity = |path: &Path| Opened::open(path).unwrap().identity().unwrap();
    let (folder_granted, page_granted) = (identity(&folder), identity(&page));
    assert_eq!(read_script(&folder, "own.js", &places, folder_granted).unwrap(), SCRIPT, "the folder granted");
    assert_eq!(read_script(&page, "own.js", &places, page_granted).unwrap(), SCRIPT, "the page file granted");

    // The page file replaced by another of the same name: the old one is
    // kept aside, so that the new one cannot take its identity.
    fs::rename(&page, root.join("101.tti.old")).unwrap();
    fs::write(&page, PAGE).unwrap();
    assert_eq!(read_script(&page, "own.js", &places, page_granted), Err(Refusal::NotTheSameFile), "another page file at the grant's path");

    // The folder replaced by another holding the same script.
    fs::rename(&folder, root.join("channel.old")).unwrap();
    channel(&folder);
    assert_eq!(read_script(&folder, "own.js", &places, folder_granted), Err(Refusal::NotTheSameFile), "another folder at the grant's path");
    assert_eq!(read_script(&folder, "own.js", &places, identity(&folder)).unwrap(), SCRIPT, "the new folder, once it is granted");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn only_a_script_is_read_beside_a_page_file() {
    let root = scratch("script-content");
    let folder = root.join("channel");
    channel(&folder);
    fs::write(folder.join("notes.js"), b"secret: no script of any channel").unwrap();
    let mut opened_late = b" ".to_vec();
    opened_late.extend_from_slice(SCRIPT);
    fs::write(folder.join("late.js"), opened_late).unwrap();
    let places = Places::new(None, Vec::new());
    let granted = Opened::open(&folder).unwrap().identity().unwrap();
    assert!(SCRIPT.starts_with(SCRIPT_OPENING));
    assert_eq!(read_script(&folder, "own.js", &places, granted).unwrap(), SCRIPT);
    for name in ["notes.js", "late.js"] {
        assert_eq!(read_script(&folder, name, &places, granted), Err(Refusal::NotAScript), "{name}");
    }
    let _ = fs::remove_dir_all(&root);
}
