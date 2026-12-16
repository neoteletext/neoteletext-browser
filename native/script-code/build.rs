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
//! - On Windows the image is placed by assembly this script writes, which
//!   names each entry wasmtime calls into from the program as a valid
//!   Control Flow Guard call target (TODO-8332): see [`windows_image`].

#![allow(clippy::disallowed_methods, clippy::disallowed_types, reason = "file access: a build script (DEC-7471 item 1)")]

#[path = "src/config.rs"]
#[allow(dead_code, reason = "the program's half of the shared file is not the build script's")]
mod config;
#[path = "../script-snapshot/src/format.rs"]
#[allow(dead_code, reason = "the program's half of the shared file is not the build script's")]
mod snapshot;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs};

use wasmtime::{Caller, Linker, Module, Store, TypedFunc};

/// The context the snapshot's prelude runs in. Any would do: the context
/// is set aside unnumbered, and a container gives it its own number.
const SNAPSHOT_CONTEXT: i32 = 2;
/// The seed its `Math.random` starts with; a container seeds it again
/// before any page's code runs (`nt_context_adopt`).
const SNAPSHOT_SEED: i64 = 1;
/// QuickJS's heap and stack limits while the snapshot is made: none
/// beyond the memory itself. A container sets its own (`nt_resume`), and
/// the prelude is the browser's own code.
const SNAPSHOT_HEAP_BYTES: i32 = i32::MAX;
const SNAPSHOT_NO_STACK_LIMIT: i32 = 0;
/// The epoch deadline while the snapshot is made: nothing advances the
/// build's engine's epoch, so it is never reached.
const SNAPSHOT_EPOCH_TICKS: u64 = u64::MAX / 2;
/// WASI's error number for a bad file descriptor (`__wasi_errno_t`).
const ERRNO_BADF: i32 = 8;
/// The stack the build's work runs on. Cranelift compiling the module and
/// the interpreter making the snapshot, both built unoptimised for a build
/// script, need more than the 1 MiB Windows gives a program's main thread:
/// there, and on Linux under `ulimit -s 1024`, the script overflowed it.
/// 8 MiB is the main thread's stack on Linux (`ulimit -s`, 8,192 KiB),
/// where the build has always run.
const BUILD_STACK_BYTES: usize = 8 * 1024 * 1024;

fn main() {
    let work = std::thread::Builder::new().name(String::from("build")).stack_size(BUILD_STACK_BYTES).spawn(build).expect("the build's thread starts");
    if let Err(panic) = work.join() {
        std::panic::resume_unwind(panic);
    }
}

/// Checks the module, compiles it into the image and makes the snapshot
/// after the prelude, on the thread `main` gives it.
fn build() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("Cargo names the manifest's folder"));
    let module_path = manifest.join("../script/qjs/nt-quickjs.wasm");
    let recorded_path = manifest.join("../script/qjs/nt-quickjs.wasm.sha256");
    let prelude_path = manifest.join("../script/qjs/nt-prelude.bytecode");
    let committed_path = manifest.join("../script-snapshot/nt-prelude.snapshot");
    for watched in
        [&module_path, &recorded_path, &prelude_path, &committed_path, &manifest.join("src/config.rs"), &manifest.join("../script-snapshot/src/format.rs")]
    {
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
    // The program's engine takes wasmtime's default, ASan-compatible code
    // exactly when wasmtime is built with AddressSanitizer, and refuses an
    // image whose setting differs (`Config::asan_compatible_code`, part of
    // the image's compatibility key). This script is never built with the
    // sanitizer, even when the program is (the fuzz targets), so the image
    // takes the target's setting, which Cargo gives as `sanitize` cfg.
    settings.asan_compatible_code(target_has_address_sanitizer());
    let engine = wasmtime::Engine::new(&settings).expect("the engine's settings are accepted");
    let image = engine.precompile_module(&module).expect("the module compiles");
    let largest = config::largest_section_alignment(&image).expect("the image is a 64-bit little-endian ELF file");
    assert!(
        usize::try_from(largest).is_ok_and(|largest| largest <= alignment),
        "a section of the image asks for {largest}-byte alignment, more than the {alignment} its static has on {system}"
    );

    let out = PathBuf::from(env::var("OUT_DIR").expect("Cargo names the output folder"));
    let image_path = out.join("nt-quickjs.cwasm");
    fs::write(&image_path, &image).expect("the image is written");
    // Written on every system, so that the crate's `include_str!` of it
    // resolves; assembled only on Windows.
    let assembly = if system == "windows" { windows_image(&image_path, &image, alignment) } else { String::new() };
    fs::write(out.join("nt-quickjs-image.s"), assembly).expect("the image's assembly is written");
    // For the test that compiles the module again for the same target.
    println!("cargo:rustc-env=NT_QUICKJS_TARGET={target}");

    // A prelude whose bytecode cannot make the snapshot leaves it empty, and
    // a committed snapshot that is not the one made here is not used:
    // containers then start by running the prelude, so that the examples
    // `prelude-bytecode` and `snapshot`, which need this crate built, can
    // still write the bytecode and the snapshot again after the prelude or
    // the module changed. The tests `the_snapshot_was_made_from_the_prelude`
    // and `the_committed_snapshot_is_the_one_the_build_made` fail the gates
    // meanwhile.
    let prelude = fs::read(&prelude_path).expect("the prelude's bytecode is readable");
    let made = make_snapshot(&module, &prelude).unwrap_or_else(|error| {
        println!("cargo:warning=no snapshot after the prelude ({}): {error}", prelude_path.display());
        Vec::new()
    });
    let committed = fs::read(&committed_path).unwrap_or_default();
    if made.is_empty() || made != committed {
        println!(
            "cargo:warning=the committed snapshot is not the one the prelude makes now, so containers run the prelude: write it again with `cargo run -p neoteletext-script-code --example snapshot > {}`",
            committed_path.display()
        );
        println!("cargo:rustc-env=NT_SNAPSHOT_STALE=1");
    }
    fs::write(out.join("nt-prelude.snapshot"), made).expect("the snapshot is written");
}

/// Whether the program is built with the address sanitizer: Cargo gives the
/// target's `sanitize` cfg values, comma-separated, to build scripts.
/// Where the program calls into the image: the entries wasmtime's own code
/// calls through a function pointer, which are the array-call trampolines
/// (`wasm[0]::array_to_wasm_trampoline[n]`, one for each function the
/// program may call) and the start function's (`module_start[0]::Array`).
/// Every other function of the image is reached only from the image's own
/// code, whose calls Control Flow Guard does not check, so it is not named
/// a target.
fn is_program_entry(name: &str) -> bool {
    name.contains("::array_to_wasm_trampoline[") || name.ends_with("::Array")
}

/// `ELF64` (System V gABI, "Sections" and "Symbol Table"): the field
/// offsets read from the file header, a section header and a symbol.
mod elf {
    /// `e_shoff`, `e_shentsize`, `e_shnum`.
    pub const SECTION_HEADERS_AT: usize = 0x28;
    pub const SECTION_HEADER_BYTES_AT: usize = 0x3A;
    pub const SECTION_COUNT_AT: usize = 0x3C;
    /// `sh_type`, `sh_flags`, `sh_offset`, `sh_size`, `sh_link`, `sh_entsize`.
    pub const SECTION_TYPE_AT: usize = 4;
    pub const SECTION_FLAGS_AT: usize = 8;
    pub const SECTION_OFFSET_AT: usize = 24;
    pub const SECTION_SIZE_AT: usize = 32;
    pub const SECTION_LINK_AT: usize = 40;
    pub const SECTION_ENTRY_BYTES_AT: usize = 56;
    /// `SHT_SYMTAB`.
    pub const SYMBOL_TABLE: u32 = 2;
    /// `SHF_EXECINSTR`.
    pub const EXECUTABLE: usize = 0x4;
    /// `st_name`, `st_info`, `st_shndx`, `st_value`.
    pub const SYMBOL_NAME_AT: usize = 0;
    pub const SYMBOL_INFO_AT: usize = 4;
    pub const SYMBOL_SECTION_AT: usize = 6;
    pub const SYMBOL_VALUE_AT: usize = 8;
    /// `STT_FUNC`, in the low four bits of `st_info`.
    pub const FUNCTION: u8 = 2;
    pub const TYPE_MASK: u8 = 0xF;
}

/// The file offsets of the image's program entries ([`is_program_entry`]):
/// each function symbol of its symbol table that names one, at its
/// section's offset in the file plus its value, in an executable section.
/// The image is wasmtime's own output, made just above; a malformed one
/// stops the build.
fn program_entries(image: &[u8]) -> Vec<usize> {
    let word = |at: usize| -> usize {
        let bytes = image.get(at..at + 8).and_then(|bytes| <[u8; 8]>::try_from(bytes).ok()).expect("the image's ELF fields lie inside it");
        usize::try_from(u64::from_le_bytes(bytes)).expect("an ELF offset fits a usize")
    };
    let long =
        |at: usize| -> u32 { u32::from_le_bytes(image.get(at..at + 4).and_then(|bytes| bytes.try_into().ok()).expect("the image's ELF fields lie inside it")) };
    let half = |at: usize| -> usize {
        usize::from(u16::from_le_bytes(image.get(at..at + 2).and_then(|bytes| bytes.try_into().ok()).expect("the image's ELF fields lie inside it")))
    };
    let headers = word(elf::SECTION_HEADERS_AT);
    let header_bytes = half(elf::SECTION_HEADER_BYTES_AT);
    let section = |index: usize| headers + index * header_bytes;
    let count = half(elf::SECTION_COUNT_AT);
    let table = (0..count).map(section).find(|&at| long(at + elf::SECTION_TYPE_AT) == elf::SYMBOL_TABLE).expect("the image has a symbol table");
    let names = word(section(usize::try_from(long(table + elf::SECTION_LINK_AT)).expect("a section index fits a usize")) + elf::SECTION_OFFSET_AT);
    let symbol_bytes = word(table + elf::SECTION_ENTRY_BYTES_AT);
    let first = word(table + elf::SECTION_OFFSET_AT);
    let symbols = word(table + elf::SECTION_SIZE_AT) / symbol_bytes;
    let name = |at: usize| -> &str {
        let start = names + usize::try_from(long(at + elf::SYMBOL_NAME_AT)).expect("a name's offset fits a usize");
        let rest = image.get(start..).expect("a symbol's name lies inside the image");
        let end = rest.iter().position(|&byte| byte == 0).expect("a symbol's name ends");
        std::str::from_utf8(&rest[..end]).expect("wasmtime's symbol names are text")
    };
    let mut entries: Vec<usize> = (0..symbols)
        .map(|index| first + index * symbol_bytes)
        .filter(|&at| image[at + elf::SYMBOL_INFO_AT] & elf::TYPE_MASK == elf::FUNCTION && is_program_entry(name(at)))
        .map(|at| {
            let holder = section(half(at + elf::SYMBOL_SECTION_AT));
            assert!(word(holder + elf::SECTION_FLAGS_AT) & elf::EXECUTABLE != 0, "{} is not in an executable section", name(at));
            let offset = word(holder + elf::SECTION_OFFSET_AT) + word(at + elf::SYMBOL_VALUE_AT);
            assert!(offset < image.len(), "{} lies outside the image", name(at));
            offset
        })
        .collect();
    entries.sort_unstable();
    entries.dedup();
    assert!(!entries.is_empty(), "the image names no array-call trampoline, so the program could call none of its functions");
    entries
}

/// The assembly that places the image in the program's code section on
/// Windows, in place of the `static` other systems use, so that the
/// program's entries into it are valid Control Flow Guard call targets
/// (TODO-8332, DEC-8322).
///
/// Built with Control Flow Guard (`-C control-flow-guard`), the program
/// checks every call through a function pointer against the table of valid
/// targets the linker writes from each object's `.gfids$y` section, and
/// ends at a call to any other address (`STATUS_STACK_BUFFER_OVERRUN`,
/// 0xC0000409, a fast fail). wasmtime enters the image through such calls,
/// and bytes in a `static` are no function the compiler knows, so every
/// script ended so. Here each entry gets a label, and the `.gfids$y`
/// section lists each by `.symidx`, as the compiler lists the functions
/// whose address the program takes. Measured in the Windows virtual
/// machine on 16 December 2026: a label listed so was called; one not
/// listed ended the program in 0xC0000409. Without Control Flow Guard the
/// linker ignores the section.
fn windows_image(path: &Path, image: &[u8], alignment: usize) -> String {
    let file = path.display().to_string().replace('\\', "/");
    let mut text = String::new();
    let _ = writeln!(text, ".section .text$nt_quickjs,\"xr\"");
    let _ = writeln!(text, ".p2align {}", alignment.trailing_zeros());
    let _ = writeln!(text, ".globl nt_quickjs_image");
    let _ = writeln!(text, "nt_quickjs_image:");
    let entries = program_entries(image);
    let mut placed = 0;
    for (index, &entry) in entries.iter().enumerate() {
        if entry > placed {
            let _ = writeln!(text, ".incbin \"{file}\", {placed}, {}", entry - placed);
        }
        let _ = writeln!(text, "nt_quickjs_entry_{index}:");
        placed = entry;
    }
    let _ = writeln!(text, ".incbin \"{file}\", {placed}, {}", image.len() - placed);
    let _ = writeln!(text, ".section .gfids$y,\"dr\"");
    for index in 0..entries.len() {
        let _ = writeln!(text, ".symidx nt_quickjs_entry_{index}");
    }
    let _ = writeln!(text, ".text");
    text
}

fn target_has_address_sanitizer() -> bool {
    env::var("CARGO_CFG_SANITIZE").is_ok_and(|sanitizers| sanitizers.split(',').any(|sanitizer| sanitizer == "address"))
}

/// The SHA-256 of `bytes`: the snapshot's identity.
fn sha256(bytes: &[u8]) -> [u8; snapshot::IDENTITY_BYTES] {
    ring::digest::digest(&ring::digest::SHA256, bytes).as_ref().try_into().expect("a SHA-256 is 32 bytes")
}

/// The host call while the snapshot is made: refused, so that the
/// prelude's top level can read nothing of a page.
#[expect(clippy::too_many_arguments, reason = "the shim's import takes these ten words")]
fn refuse_host_call(_: Caller<'_, ()>, _: i32, op: i32, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32, _: i32) -> wasmtime::Result<()> {
    Err(wasmtime::format_err!("the prelude's top level made host call {op}: it must read a page's information on first use"))
}

/// The snapshot of a container after the prelude ran ([`snapshot`]): the
/// module compiled for the build machine and run as a container runs it,
/// with imports that refuse every host call. The prelude's top level reads
/// nothing of a page (TODO-7704 step 3, precondition (a)); a host call
/// from it fails the build here, so the snapshot can never hold one page's
/// answers. The memory is the same whatever system or processor the
/// browser is built for: a WebAssembly memory has one layout.
fn make_snapshot(module: &[u8], prelude: &[u8]) -> Result<Vec<u8>, String> {
    let engine = wasmtime::Engine::new(&config::config()).expect("the build machine's engine is made");
    let compiled = Module::new(&engine, module).expect("the module compiles for the build machine");
    let mut linker = Linker::<()>::new(&engine);
    linker.func_wrap("nt", "call", refuse_host_call).expect("linked");
    linker.func_wrap("nt", "check", || {}).expect("linked");
    // The prelude is never interrupted while the snapshot is made.
    linker.func_wrap("nt", "interrupt", || 0_i32).expect("linked");
    linker
        .func_wrap("wasi_snapshot_preview1", "clock_time_get", |_: i32, _: i64, _: i32| -> wasmtime::Result<i32> {
            Err(wasmtime::format_err!("the prelude's top level read the clock"))
        })
        .expect("linked");
    linker
        .func_wrap("wasi_snapshot_preview1", "fd_write", |_: i32, _: i32, _: i32, _: i32| -> wasmtime::Result<i32> {
            Err(wasmtime::format_err!("the prelude's top level wrote to a stream"))
        })
        .expect("linked");
    linker.func_wrap("wasi_snapshot_preview1", "fd_close", |_: i32| ERRNO_BADF).expect("linked");
    linker.func_wrap("wasi_snapshot_preview1", "fd_seek", |_: i32, _: i64, _: i32, _: i32| ERRNO_BADF).expect("linked");
    linker.func_wrap("wasi_snapshot_preview1", "fd_fdstat_get", |_: i32, _: i32| ERRNO_BADF).expect("linked");

    let mut store = Store::new(&engine, ());
    store.set_epoch_deadline(SNAPSHOT_EPOCH_TICKS);
    let instance = linker.instantiate(&mut store, &compiled).expect("the module instantiates");
    let memory = instance.get_memory(&mut store, "memory").expect("the module exports its memory");
    let function = |store: &mut Store<()>, name: &str| instance.get_func(&mut *store, name).unwrap_or_else(|| panic!("the module exports {name}"));
    let initialise: TypedFunc<(), ()> = function(&mut store, "_initialize").typed(&store).expect("typed");
    let init: TypedFunc<(i32, i32, i32), i32> = function(&mut store, "nt_init").typed(&store).expect("typed");
    let open: TypedFunc<(i32, i64), i32> = function(&mut store, "nt_context_open").typed(&store).expect("typed");
    let alloc: TypedFunc<i32, i32> = function(&mut store, "nt_alloc").typed(&store).expect("typed");
    let free: TypedFunc<i32, ()> = function(&mut store, "nt_free").typed(&store).expect("typed");
    let run: TypedFunc<(i32, i32, i32), i32> = function(&mut store, "nt_run").typed(&store).expect("typed");
    let set_aside: TypedFunc<i32, i32> = function(&mut store, "nt_context_set_aside").typed(&store).expect("typed");

    initialise.call(&mut store, ()).expect("the C library starts");
    assert_eq!(init.call(&mut store, (SNAPSHOT_HEAP_BYTES, SNAPSHOT_NO_STACK_LIMIT, 0)).expect("QuickJS starts"), 0, "QuickJS started");
    assert_eq!(open.call(&mut store, (SNAPSHOT_CONTEXT, SNAPSHOT_SEED)).expect("the context opens"), 0, "the context was made");
    let length = i32::try_from(prelude.len()).expect("the prelude's bytecode is under 2 GiB");
    let code = alloc.call(&mut store, length).expect("the bytecode's room is allocated");
    let at = usize::try_from(code).ok().filter(|at| *at != 0).expect("the module had room for the prelude's bytecode");
    memory.data_mut(&mut store)[at..at + prelude.len()].copy_from_slice(prelude);
    let bits = run.call(&mut store, (SNAPSHOT_CONTEXT, code, length)).map_err(|error| format!("{error:#}"))?;
    if bits != 0 {
        return Err(format!("the prelude threw or left a rejection (bits {bits:#x})"));
    }
    // QuickJS copied what it read, and the container frees the bytecode
    // as soon as it ran. Zeroed first, its megabyte is not in the
    // snapshot, so every container copies that much less at its start.
    memory.data_mut(&mut store)[at..at + prelude.len()].fill(0);
    free.call(&mut store, code).expect("the bytecode's room is freed");
    assert_eq!(set_aside.call(&mut store, SNAPSHOT_CONTEXT).expect("the context is set aside"), 0, "the context was set aside");
    Ok(snapshot::encode(memory.data(&store), sha256).expect("the memory's size fits the snapshot's numbers"))
}
