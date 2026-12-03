//! The safe file operations against what a compromised updater can leave
//! in its staging folder (TODO-7592, finding P06-1 of the security review
//! of 3 December 2026): a FIFO where a plain file is expected never makes
//! a read wait, and a name that is not a folder is removed as a folder is.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test")]

use std::fs;
use std::path::{Path, PathBuf};

use update::files;

/// A new, empty folder of the test's own.
fn scratch(name: &str) -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("update-files-{name}"));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// Makes a FIFO at `path` with the system's `mkfifo`, as the updater could
/// with `mknod`.
#[cfg(unix)]
fn make_fifo(path: &Path) {
    assert!(std::process::Command::new("mkfifo").arg(path).status().unwrap().success(), "mkfifo {}", path.display());
}

/// Finding P06-1: the read of a FIFO returns a refusal at once. Before the
/// fix the open waited for a writer that never came; the bounded wait
/// turns that into a failure.
#[cfg(unix)]
#[test]
fn read_regular_refuses_a_fifo_without_waiting() {
    /// Far longer than a refusal takes (it reads nothing), and short
    /// enough that a read that waits fails the test promptly.
    const RETURNS_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);
    /// More than the read is ever given: it must refuse before reading.
    const MAX: u64 = 1024;
    let folder = scratch("fifo");
    let fifo = folder.join("manifest");
    make_fifo(&fifo);
    let (sender, receiver) = std::sync::mpsc::channel();
    let read = fifo.clone();
    std::thread::spawn(move || {
        let _ = sender.send(files::read_regular(&read, MAX).map_err(|error| error.to_string()));
    });
    let Ok(result) = receiver.recv_timeout(RETURNS_WITHIN) else {
        // Opened for reading and writing, a FIFO has its writer, which
        // frees the thread still waiting in its open.
        let _writer = fs::OpenOptions::new().read(true).write(true).open(&fifo);
        panic!("read_regular still waited on a FIFO after {RETURNS_WITHIN:?}");
    };
    let refused = result.expect_err("a FIFO is not a plain file");
    assert!(refused.contains("not a plain file"), "{refused}");
    fs::remove_dir_all(&folder).unwrap();
}

/// Finding P06-1's recovery: what the launcher removes from staging may be
/// any name the updater made, not only a folder, and each kind goes.
#[test]
fn remove_tree_removes_a_name_that_is_not_a_folder() {
    let folder = scratch("not-a-folder");
    let file = folder.join("9.9.9");
    fs::write(&file, b"not a folder").unwrap();
    files::remove_tree(&file).unwrap();
    assert!(fs::symlink_metadata(&file).is_err(), "a plain file is removed");
    #[cfg(unix)]
    {
        let fifo = folder.join("9.9.8");
        make_fifo(&fifo);
        files::remove_tree(&fifo).unwrap();
        assert!(fs::symlink_metadata(&fifo).is_err(), "a FIFO is removed");
        let kept = folder.join("kept");
        fs::create_dir(&kept).unwrap();
        fs::write(kept.join("inside"), b"left alone").unwrap();
        let link = folder.join("9.9.7");
        std::os::unix::fs::symlink(&kept, &link).unwrap();
        files::remove_tree(&link).unwrap();
        assert!(fs::symlink_metadata(&link).is_err(), "a link is removed");
        assert!(kept.join("inside").is_file(), "what the link named is left alone");
    }
    files::remove_tree(&folder.join("never there")).unwrap();
    fs::remove_dir_all(&folder).unwrap();
}
