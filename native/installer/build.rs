//! The release the installer carries (`installation-and-updates.md`
//! section 4.2): the folder `NEOTELETEXT_INSTALLER_PAYLOAD` names at build
//! time holds `NeoTeletext.exe` (the stub), `launcher.exe`, and one
//! version's folder, named by its version, as the release tool laid it
//! out, signed and listed. Each file is built into the installer, so the
//! one signed program carries the whole first install; without the
//! variable the installer carries nothing and installs nothing.
//!
//! The program carries the browser's icon (decision 124): the art as a
//! resource file (`icon::windows`), which the MSVC linker takes as an
//! input, so Explorer, the Start menu and the taskbar show it.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a build script (DEC-7471 item 1)")]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const VARIABLE: &str = "NEOTELETEXT_INSTALLER_PAYLOAD";

/// Every file under `folder`, by its path there with `/` between parts.
fn files(base: &Path, folder: &Path, out: &mut Vec<(String, PathBuf)>) {
    for entry in std::fs::read_dir(folder).expect("the payload's folders can be read") {
        let path = entry.expect("the payload's folders can be read").path();
        if path.is_dir() {
            files(base, &path, out);
        } else {
            let relative = path.strip_prefix(base).expect("under the payload").to_str().expect("a name that is text").replace('\\', "/");
            out.push((relative, path.canonicalize().expect("a file of the payload")));
        }
    }
}

/// `LOAD_LIBRARY_SEARCH_SYSTEM32`, as the MSVC linker's
/// `/DEPENDENTLOADFLAG` takes it (Microsoft's linker documentation;
/// `LoadLibraryExW`'s flags in `libloaderapi.h`): the installer's imported
/// libraries, `wintrust.dll` and `crypt32.dll` among them, are loaded from
/// System32 alone, never from the Downloads folder it is run from, where a
/// planted one would otherwise be loaded first (finding F-25, CWE-427).
const SEARCH_SYSTEM32: &str = "0x800";

fn main() {
    let windows = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|env| env == "msvc");
    if windows && msvc {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:{SEARCH_SYSTEM32}");
        // The program's icon (decision 124): the art as a resource file,
        // which the MSVC linker takes as an input.
        let out = std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR");
        let resource = icon::windows::write_resource_file(Path::new(&out)).expect("the icon's resource file is written");
        println!("cargo:rustc-link-arg-bin=neoteletext-installer={}", resource.display());
    }
    println!("cargo:rerun-if-env-changed={VARIABLE}");
    let mut out = String::from("/// The release's files, by their paths in the payload.\npub const FILES: &[(&str, &[u8])] = &[\n");
    if let Some(folder) = std::env::var_os(VARIABLE) {
        let folder = PathBuf::from(folder);
        println!("cargo:rerun-if-changed={}", folder.display());
        let mut found = Vec::new();
        files(&folder, &folder, &mut found);
        found.sort();
        for (name, path) in found {
            println!("cargo:rerun-if-changed={}", path.display());
            // Written as string literals by `{:?}`, which escapes them, so no
            // file's name can end the literal (finding F-89).
            let _ = writeln!(out, "    ({name:?}, include_bytes!({:?})),", path.to_str().expect("a payload path that is text"));
        }
    }
    out.push_str("];\n");
    let target = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR")).join("payload.rs");
    std::fs::write(target, out).expect("the payload's list can be written");
}
