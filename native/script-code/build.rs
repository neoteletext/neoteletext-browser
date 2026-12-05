//! Compiles the script engine's module, `native/script/qjs/nt-quickjs.wasm`,
//! with Cranelift for the target into a wasmtime image, which the crate
//! embeds in the program's executable section (DESIGN.md sections 2.1 and
//! 4.1; DEC-7699 item 1, TODO-7701).
//!
//! - The module is refused unless its SHA-256 is the recorded one, which
//!   the gates rebuild it to (TODO-7277).
//! - The target is named explicitly, so Cranelift compiles for the target's
//!   own baseline processor features and never for the build machine's
//!   (DESIGN.md section 3.2): a machine without a feature the image used
//!   would refuse it.
//! - The image is refused unless its sections fit the alignment of the
//!   static that holds it on the target's system.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a build script (DEC-7471 item 1)")]

#[path = "src/config.rs"]
#[allow(dead_code, reason = "the program's half of the shared file is not the build script's")]
mod config;

use std::fmt::Write as _;
use std::path::PathBuf;
use std::{env, fs};

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("Cargo names the manifest's folder"));
    let module_path = manifest.join("../script/qjs/nt-quickjs.wasm");
    let recorded_path = manifest.join("../script/qjs/nt-quickjs.wasm.sha256");
    for watched in [&module_path, &recorded_path, &manifest.join("src/config.rs")] {
        println!("cargo:rerun-if-changed={}", watched.display());
    }
    let module = fs::read(&module_path).expect("the script engine's module is readable");
    let recorded = fs::read_to_string(&recorded_path).expect("the module's recorded SHA-256 is readable");
    let recorded = recorded.split_whitespace().next().expect("the record holds a SHA-256");
    let digest = ring::digest::digest(&ring::digest::SHA256, &module);
    let found = digest.as_ref().iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    });
    assert_eq!(found, recorded, "nt-quickjs.wasm is not the recorded module: rebuild it with native/script/qjs/build.sh");

    let target = env::var("TARGET").expect("Cargo names the target");
    let system = env::var("CARGO_CFG_TARGET_OS").expect("Cargo names the target's system");
    let alignment = config::image_alignment(&system).unwrap_or_else(|| panic!("the browser is not built for {system}, so the image has no alignment there"));
    let mut settings = config::config();
    settings.target(&target).expect("Cranelift compiles for the target");
    settings.cranelift_opt_level(wasmtime::OptLevel::Speed);
    let engine = wasmtime::Engine::new(&settings).expect("the engine's settings are accepted");
    let image = engine.precompile_module(&module).expect("the module compiles");
    let largest = config::largest_section_alignment(&image).expect("the image is a 64-bit little-endian ELF file");
    assert!(
        usize::try_from(largest).is_ok_and(|largest| largest <= alignment),
        "a section of the image asks for {largest}-byte alignment, more than the {alignment} its static has on {system}"
    );

    let out = PathBuf::from(env::var("OUT_DIR").expect("Cargo names the output folder"));
    fs::write(out.join("nt-quickjs.cwasm"), &image).expect("the image is written");
    // For the test that compiles the module again for the same target.
    println!("cargo:rustc-env=NT_QUICKJS_TARGET={target}");
}
