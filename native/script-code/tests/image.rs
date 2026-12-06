//! The embedded image (DEC-7699 items 1 and 4; TODO-7701 step 7): it is
//! exactly what Cranelift makes of the module, it needs no WebAssembly
//! feature beyond the configuration's and the configuration none beyond
//! the module's, its sections fit its alignment, it loads in place, and
//! it lies in the program's executable code.

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a test (DEC-7471 item 1)")]
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "tests")]

use neoteletext_script_code::{NEEDED_FEATURES, config, image, image_alignment, largest_section_alignment, loaded};
use wasmtime::{Engine, Module, OptLevel, WasmFeatures};

/// The module the build script compiled, as committed.
const MODULE: &[u8] = include_bytes!("../../script/qjs/nt-quickjs.wasm");

/// Reproducible (DESIGN.md section 4.1): compiling the module again here,
/// with the same release, configuration and target, gives the embedded
/// image byte for byte. This is also what keeps the in-place load sound:
/// the bytes are wasmtime's own output (section 4.3 item 1).
#[test]
fn the_image_is_a_fresh_compilation_of_the_module_byte_for_byte() {
    let mut settings = config();
    settings.target(env!("NT_QUICKJS_TARGET")).unwrap();
    settings.cranelift_opt_level(OptLevel::Speed);
    let fresh = Engine::new(&settings).unwrap().precompile_module(MODULE).unwrap();
    assert!(fresh == image(), "the embedded image ({} bytes) is not a fresh compilation of the module ({} bytes)", image().len(), fresh.len());
}

/// Whether the module validates with exactly `features` on.
fn validates_with(features: WasmFeatures) -> bool {
    let mut settings = config();
    settings.wasm_features(WasmFeatures::all(), false);
    settings.wasm_features(features, true);
    Module::validate(&Engine::new(&settings).unwrap(), MODULE).is_ok()
}

/// DESIGN.md section 3.1: only what the module uses is on. With the
/// configuration's features the module validates; with any one of them
/// taken away it does not; and bulk memory and reference types, which the
/// design names, are not among them.
#[test]
fn the_module_needs_exactly_the_features_the_configuration_turns_on() {
    assert!(validates_with(NEEDED_FEATURES), "the module does not validate with the configuration's features");
    for feature in NEEDED_FEATURES.iter() {
        assert!(!validates_with(NEEDED_FEATURES.difference(feature)), "the module validates without {feature:?}, so the configuration need not turn it on");
    }
    for refused in [WasmFeatures::BULK_MEMORY, WasmFeatures::BULK_MEMORY_OPT, WasmFeatures::REFERENCE_TYPES, WasmFeatures::SIMD, WasmFeatures::THREADS] {
        assert!(!NEEDED_FEATURES.contains(refused), "{refused:?} is turned on");
    }
}

/// TODO-7701 step 3: every section of the image lies at an alignment its
/// static gives it, and the static is where that alignment puts it, as
/// wasmtime checks when it loads.
#[test]
fn the_images_sections_fit_its_alignment() {
    let alignment = image_alignment(std::env::consts::OS).unwrap();
    let largest = largest_section_alignment(image()).unwrap();
    assert!(usize::try_from(largest).unwrap() <= alignment, "a section asks for {largest} bytes, the static has {alignment}");
    assert_eq!(image().as_ptr().align_offset(alignment), 0);
}

/// The image loads in place, once for the process: a second call gives
/// the same load, and the module is the script engine's, exporting its
/// memory.
#[test]
fn the_image_loads_once_in_place() {
    let first = loaded().unwrap();
    let second = loaded().unwrap();
    assert!(std::ptr::eq(first, second));
    assert!(first.module.exports().any(|export| export.name() == "memory"));
}

/// Plan A on Linux (DESIGN.md section 2.1; work package 0's header check,
/// made from inside the process): the image lies in a mapping of the
/// program file that is readable and executable and not writable, and
/// after the load no anonymous mapping is executable, so the process made
/// no executable memory of its own.
#[cfg(target_os = "linux")]
#[test]
fn on_linux_the_image_is_the_programs_own_code_and_no_memory_was_made_executable() {
    loaded().unwrap();
    let start = image().as_ptr() as usize;
    let end = start + image().len();
    let program = std::env::current_exe().unwrap().canonicalize().unwrap();
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
    let mut covered = start;
    for line in maps.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let (low, high) = fields[0].split_once('-').unwrap();
        let (low, high) = (usize::from_str_radix(low, 16).unwrap(), usize::from_str_radix(high, 16).unwrap());
        let path = fields.get(5).copied().unwrap_or("");
        if high > start && low < end {
            assert_eq!(fields[1], "r-xp", "the image's pages at {low:x} are mapped {}", fields[1]);
            assert_eq!(std::path::Path::new(path), program, "the image's pages at {low:x} are not the program's own");
            covered = covered.max(high);
        }
        let anonymous = path.is_empty() || (path.starts_with('[') && path != "[vdso]" && path != "[vsyscall]");
        assert!(!(anonymous && fields[1].contains('x')), "an anonymous mapping is executable: {line}");
    }
    assert!(covered >= end, "the image is not wholly in the program's mappings");
}
