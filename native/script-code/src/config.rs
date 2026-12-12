//! The one engine configuration that both the build script, which compiles
//! the module, and the program, which loads the image, make (DESIGN.md
//! section 3, DEC-7699 items 4 to 7). wasmtime refuses an image whose
//! settings differ from the loading engine's (`serialization` in wasmtime
//! 51, `check_compatible`), so there is one function for both. The build
//! script includes this file by path.

use wasmtime::{Config, WasmFeatures};

/// The most native stack the module's code may use under one entry from
/// the host (`Config::max_wasm_stack`): wasmtime checks it in every
/// function's prologue and traps with `StackOverflow`, the container's
/// `Stop::Stack` (DESIGN.md section 3.4). It replaces the interpreter's
/// limit on nested calls.
///
/// 1 MiB, so that recursion without end is the same stop on every
/// processor: this bound is reached before QuickJS's own check of its
/// 768 KiB stack in linear memory (`QUICKJS_STACK_BYTES`) on x86-64 and on
/// `AArch64` alike, where at 2 MiB `AArch64` reached QuickJS's check first and
/// threw a `RangeError` (work package 0, TODO-7700). Measured on 6 December
/// 2026 (TODO-7702 step 4): a plain JavaScript recursion reaches 1,233
/// calls deep on x86-64 and one through a native callback (`[].map`) 345,
/// against 2,188 and 594 under wasmi's limit of 16,384 nested calls. It
/// also leaves room for the host's own frames on the thread that runs the
/// module: the script host's scripts thread has 8 MiB (`SCRIPT_STACK_BYTES`,
/// asserted there), and a test thread 2 MiB, Rust's default for a spawned
/// thread.
pub const MAX_WASM_STACK_BYTES: usize = 1024 * 1024;

/// The WebAssembly features the module needs, and no other: each is
/// shown needed, and the set enough, by this crate's tests. Every other
/// proposal is refused, so a module that used one would fail to compile at
/// build time.
/// - `SIGN_EXTENSION` and `SATURATING_FLOAT_TO_INT`: instructions clang
///   emits for C's conversions.
/// - `FLOATS`: QuickJS's numbers are doubles.
/// - `CALL_INDIRECT_OVERLONG`: clang 21 encodes `call_indirect`'s table
///   index as a multi-byte LEB128, which the WebAssembly Core
///   Specification 2.0 allows (section 5.4.1, control instructions) and a
///   validator of version 1.0 refuses ("zero byte expected"; measured by
///   work package 0, TODO-7700). Reference types themselves, which
///   carry this encoding with them, are not needed, and stay off; nor are
///   mutable globals across the boundary or multiple results.
///
/// Bulk memory above all stays off (DEC-7334, finding S-04): `memory.copy`
/// and `memory.fill` are single instructions an epoch check cannot
/// interrupt, so a module holding one is refused when it is compiled.
pub const NEEDED_FEATURES: WasmFeatures =
    WasmFeatures::SIGN_EXTENSION.union(WasmFeatures::SATURATING_FLOAT_TO_INT).union(WasmFeatures::FLOATS).union(WasmFeatures::CALL_INDIRECT_OVERLONG);

/// The settings the build and the program share:
/// - time limits by epoch, and no fuel (DEC-7699 item 6): the compiled
///   code checks the epoch at every loop head and function entry;
/// - guard pages and signals-based traps, wasmtime's defaults, so the
///   compiled code needs no bounds check on a memory access (item 5);
/// - the native stack bounded by [`MAX_WASM_STACK_BYTES`] (item 7);
/// - memory made from a copy-on-write image where the system allows it,
///   never moved, and the table filled lazily (DESIGN.md section 3.3);
/// - only [`NEEDED_FEATURES`].
#[must_use]
pub fn config() -> Config {
    let mut config = Config::new();
    config.epoch_interruption(true);
    config.consume_fuel(false);
    config.max_wasm_stack(MAX_WASM_STACK_BYTES);
    config.signals_based_traps(true);
    config.memory_init_cow(true);
    config.memory_may_move(false);
    config.table_lazy_init(true);
    config.wasm_features(WasmFeatures::all(), false);
    config.wasm_features(NEEDED_FEATURES, true);
    config
}

/// The alignment of the image's static in the program, for each system
/// the browser is built for (`target_os`). wasmtime checks that every
/// section of the image lies at its own alignment (`code_memory.rs`), so
/// the image's start must be aligned to the largest: measured by work
/// package 0, 4 KiB for x86-64 and 16 KiB for aarch64-apple-darwin. Linux
/// takes 64 KiB, the largest page an `AArch64` Linux kernel may use; macOS
/// 16 KiB, the most ld64 allows a `__TEXT` section (asked for more, it
/// reduces it with a warning); Windows the Microsoft linker's section
/// alignment, [`MICROSOFT_LINKER_SECTION_ALIGNMENT`].
pub const IMAGE_ALIGNMENTS: [(&str, usize); 3] = [("linux", 64 * 1024), ("macos", 16 * 1024), ("windows", MICROSOFT_LINKER_SECTION_ALIGNMENT)];

/// The section alignment the Microsoft linker gives a program unless
/// `/ALIGN` says otherwise: the 4 KiB page of x64 and ARM64 Windows
/// (Microsoft's linker reference, `/ALIGN`). An object section that asks
/// for more stops the link with LNK1164, "section alignment greater than
/// /ALIGN value", which a COFF section's own limit of 8 KiB
/// (`IMAGE_SCN_ALIGN_8192BYTES`) does not prevent: asked for 8 KiB, every
/// program holding the image failed to link (13 December 2026). The image
/// takes the page the loader maps anyway rather than every Windows program
/// taking a larger `/ALIGN`.
pub const MICROSOFT_LINKER_SECTION_ALIGNMENT: usize = 4 * 1024;

/// The image's alignment on `target_os`; none for a system the browser is
/// not built for.
#[must_use]
pub fn image_alignment(target_os: &str) -> Option<usize> {
    IMAGE_ALIGNMENTS.iter().find(|(system, _)| *system == target_os).map(|(_, alignment)| *alignment)
}

/// The ELF file header's fields this reads (the System V ABI, "ELF Header"):
/// where the section headers start, how long each is, and how many there
/// are, for a 64-bit file. wasmtime writes its image as a 64-bit ELF file
/// on every system.
const SECTION_HEADERS_AT: usize = 0x28;
const SECTION_HEADER_BYTES_AT: usize = 0x3A;
const SECTION_COUNT_AT: usize = 0x3C;
/// Where a 64-bit section header holds `sh_addralign` (the System V ABI,
/// "Section Header").
const SECTION_ALIGNMENT_AT: usize = 0x30;
/// The ELF identification's class and data bytes, and the values of a
/// 64-bit little-endian file (the System V ABI, "ELF Identification").
const CLASS_AT: usize = 4;
const DATA_AT: usize = 5;
const CLASS_64: u8 = 2;
const DATA_LITTLE_ENDIAN: u8 = 1;

/// The largest alignment any section of `image` asks for; none when it is
/// not a 64-bit little-endian ELF file whose section headers lie inside it.
#[must_use]
pub fn largest_section_alignment(image: &[u8]) -> Option<u64> {
    if image.get(CLASS_AT) != Some(&CLASS_64) || image.get(DATA_AT) != Some(&DATA_LITTLE_ENDIAN) {
        return None;
    }
    let word = |at: usize| image.get(at..at.checked_add(8)?).and_then(|bytes| bytes.try_into().ok()).map(u64::from_le_bytes);
    let half = |at: usize| image.get(at..at.checked_add(2)?).and_then(|bytes| bytes.try_into().ok()).map(u16::from_le_bytes);
    let headers = usize::try_from(word(SECTION_HEADERS_AT)?).ok()?;
    let header_bytes = usize::from(half(SECTION_HEADER_BYTES_AT)?);
    let count = usize::from(half(SECTION_COUNT_AT)?);
    (0..count).try_fold(1, |largest, index| {
        let at = headers.checked_add(index.checked_mul(header_bytes)?)?.checked_add(SECTION_ALIGNMENT_AT)?;
        Some(word(at)?.max(largest))
    })
}

#[cfg(test)]
mod tests {
    use super::{MICROSOFT_LINKER_SECTION_ALIGNMENT, image_alignment};

    #[test]
    fn the_windows_image_asks_no_more_than_the_microsoft_linkers_section_alignment() {
        let windows = image_alignment("windows").expect("the browser is built for Windows");
        assert!(
            windows <= MICROSOFT_LINKER_SECTION_ALIGNMENT,
            "the image asks for {windows}-byte alignment, which stops the Microsoft linker at {MICROSOFT_LINKER_SECTION_ALIGNMENT}"
        );
    }
}
