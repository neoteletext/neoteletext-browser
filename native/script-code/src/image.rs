//! The compiled image inside the program's own executable section, and the
//! one load of it (plan A, DESIGN.md section 2.1; DEC-7699 item 1). The
//! crate's only unsafe code is here: the attribute that places the image
//! and the call that uses it in place, each sound for the reasons given at
//! it (DESIGN.md section 4.3; DEC-7709 answer 1, requirement 10.12).
#![expect(unsafe_code, reason = "plan A's two sites: placing the image in the program's code, and wasmtime's in-place load of it (DEC-7709 answer 1)")]

use std::ptr::NonNull;
use std::sync::{Arc, OnceLock};

use wasmtime::{CustomCodeMemory, Engine, Module};

use crate::config::{self, config};

/// The image the build script compiled.
macro_rules! compiled_image {
    () => {
        include_bytes!(concat!(env!("OUT_DIR"), "/nt-quickjs.cwasm"))
    };
}

/// The image's length in bytes.
const IMAGE_BYTES: usize = compiled_image!().len();

/// The image's bytes at the alignment [`config::IMAGE_ALIGNMENTS`] gives
/// the system. `repr(align)` takes only a literal, so each is written
/// again here, and held equal below.
#[cfg_attr(target_os = "linux", repr(C, align(65536)))]
#[cfg_attr(target_os = "macos", repr(C, align(16384)))]
#[cfg_attr(windows, repr(C, align(4096)))]
struct Aligned([u8; IMAGE_BYTES]);

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
compile_error!("the script engine's image is placed only on the systems the browser is built for (requirement 15.1)");

#[cfg(target_os = "linux")]
const SYSTEM: &str = "linux";
#[cfg(target_os = "macos")]
const SYSTEM: &str = "macos";
#[cfg(windows)]
const SYSTEM: &str = "windows";

/// The alignment this system's image has, as the build script checked the
/// image's sections against.
fn alignment() -> Option<usize> {
    config::image_alignment(SYSTEM)
}

/// The image, in each system's ordinary code section, so that the
/// operating system's loader maps it read-and-execute with the rest of the
/// program, and the program's signatures cover it as they cover every
/// other instruction of it.
// SAFETY: `link_section` is unsafe because a wrong section can break the
// program's layout. Each name is the system's ordinary code section, which
// the linker merges with the program's own text: `.text.*` on ELF, a
// section of the `__TEXT` segment on Mach-O, and `.text$*` (grouped into
// `.text`) on PE. The static is plain bytes that nothing writes; that the
// section is mapped executable and nothing else is tested by reading the
// process's own mappings (`tests/image.rs`).
#[cfg_attr(target_os = "linux", unsafe(link_section = ".text.nt_quickjs"))]
#[cfg_attr(target_os = "macos", unsafe(link_section = "__TEXT,__nt_quickjs"))]
#[cfg(not(windows))]
static IMAGE: Aligned = Aligned(*compiled_image!());

// On Windows the build script's assembly places the same bytes in `.text$*`
// (grouped into `.text`), with each entry wasmtime calls into named a valid
// Control Flow Guard call target (TODO-8332): `windows_image` in `build.rs`.
#[cfg(windows)]
std::arch::global_asm!(include_str!(concat!(env!("OUT_DIR"), "/nt-quickjs-image.s")));

#[cfg(windows)]
unsafe extern "C" {
    /// The image the build script's assembly places, at the alignment it
    /// was checked against.
    static nt_quickjs_image: Aligned;
}

/// The image's bytes, where the program holds them.
#[must_use]
pub fn image() -> &'static [u8] {
    #[cfg(not(windows))]
    let image = &IMAGE;
    // SAFETY: the symbol is the image's first byte, defined by the build
    // script's assembly with `IMAGE_BYTES` bytes after it from the same file
    // `compiled_image!` reads, aligned as `Aligned` asks (`load` checks it);
    // nothing writes it.
    #[cfg(windows)]
    let image = unsafe { &nt_quickjs_image };
    &image.0
}

/// The alignment native `AArch64` code needs of its text: `adrp`'s
/// page-relative addressing takes 4 KiB pages (wasmtime 51,
/// `code_memory.rs`, `custom_publish`). The hook maps and protects
/// nothing, so the system's page size is not asked for.
const TEXT_ALIGNMENT: usize = 4096;

/// Plan A's code-memory hook: the pages are already executable, because
/// the loader mapped them so from the program file, so publishing and
/// unpublishing do nothing, and no instruction cache needs clearing, since
/// nothing was written. The process therefore never asks for executable
/// memory (DESIGN.md section 2.1).
struct InPlace;

impl CustomCodeMemory for InPlace {
    fn required_alignment(&self) -> usize {
        TEXT_ALIGNMENT
    }

    fn publish_executable(&self, _start: *const u8, _length: usize) -> wasmtime::Result<()> {
        Ok(())
    }

    fn unpublish_executable(&self, _start: *const u8, _length: usize) -> wasmtime::Result<()> {
        Ok(())
    }
}

/// The engine and the module made from the image: what every container of
/// the process shares.
pub struct Loaded {
    /// The engine, with the shared configuration ([`config::config`]).
    pub engine: Engine,
    /// The module, its code where the program holds it.
    pub module: Module,
}

/// The one load, made at the first call of [`loaded`] and kept for the
/// process's life.
static LOADED: OnceLock<Result<Loaded, String>> = OnceLock::new();

/// The engine and the module, made at the first call and kept for the
/// process's life. Only one module made from the image may exist at a
/// time: wasmtime's global registry of code asserts that no two modules
/// occupy the same addresses (`module/registry.rs`, `register_code`), so a
/// second in-place load while the first lived would end the program
/// (measured by work package 0, TODO-7700). Keeping the one load for the
/// process's life meets that.
///
/// # Errors
/// What wasmtime said when the engine or the module could not be made: a
/// fault of the build, or a processor without a feature the image needs.
pub fn loaded() -> Result<&'static Loaded, &'static str> {
    LOADED.get_or_init(|| load().map_err(|error| format!("{error:#}"))).as_ref().map_err(String::as_str)
}

/// Advances the engine's epoch, if the image has been loaded: every entry
/// running then that has reached its epoch deadline traps, or asks its
/// store whether its time has passed (DEC-7699 item 6). Safe from any
/// thread; it makes nothing.
pub fn advance_epoch() {
    if let Some(Ok(loaded)) = LOADED.get() {
        loaded.engine.increment_epoch();
    }
}

fn load() -> wasmtime::Result<Loaded> {
    let required = alignment().ok_or_else(|| wasmtime::format_err!("no image alignment is recorded for {SYSTEM}"))?;
    if align_of::<Aligned>() != required || image().as_ptr().align_offset(required) != 0 {
        return Err(wasmtime::format_err!("the image is not at the {required}-byte alignment its sections were checked against"));
    }
    let mut settings = config();
    settings.with_custom_code_memory(Some(Arc::new(InPlace)));
    let engine = Engine::new(&settings)?;
    // SAFETY: wasmtime 51's conditions (`Module::deserialize_raw`, module.rs):
    // the bytes must be what this wasmtime's own `precompile_module` wrote,
    // and the memory must outlive the module and never change.
    // - They are: the build script compiled them with this same release
    //   and the same configuration from the module whose SHA-256 it checked,
    //   and `tests/image.rs` holds them equal to a fresh compilation.
    // - Nothing outside the build can supply or change them: they are part
    //   of the program, and no file, pipe or message is read to get them.
    // - A `static` lives as long as the program, in a read-and-execute
    //   segment, and the image has no relocations to apply (wasmtime refuses
    //   one that has). Making the program's code writable again is refused
    //   by Arbitrary Code Guard on Windows and code signing on macOS, and on
    //   Linux would take code already running in the process.
    // wasmtime also checks the image's header, its own version, the
    // engine's settings and the processor's features before using it.
    let module = unsafe { Module::deserialize_raw(&engine, NonNull::from(image())) }?;
    Ok(Loaded { engine, module })
}
