//! The WebAssembly container (DEC-7246, DEC-7256; DEC-7693 version 2,
//! DEC-7699; script-api.md sections 3.2 and 10.1): QuickJS compiled to
//! WebAssembly (`qjs/nt-quickjs.wasm`, built by `qjs/build.sh`), compiled
//! to machine code by Cranelift when the browser is built and run by
//! wasmtime in place, from the program's own code
//! (`neoteletext-script-code`), under a memory cap and time limits.
//!
//! The module's only ways out are the host call `nt.call`, the clock check
//! `nt.check`, the interrupt question `nt.interrupt`, and the few system calls of WASI preview 1 that the C
//! library's start-up, clock and standard streams import. Each is provided
//! here by hand and no other import exists, so a module that asked for any
//! other would fail to link and never run.
//!
//! **Time** (section 3.2 rules 5 and 6; the security review's finding
//! S-04, TODO-7270; DEC-7699 item 6). Every entry into the module has a
//! deadline on the scripts' clock ([`crate::clock`]), kept in the store,
//! and an epoch deadline one tick ahead. The compiled code checks the
//! epoch at every loop head and function entry; the watchdog thread
//! ([`crate::watchdog`]) advances it when the entry's deadline passes, and
//! the store then asks whether its own deadline has passed, and if so
//! traps. The clock is also read before and after every host call and
//! every WASI call; for every [`HOST_COPY_CHECK_BYTES`] a host call
//! copies; and by the module's own memory functions for every
//! [`HOST_COPY_CHECK_BYTES`] they copy or fill (`nt.check`). The module
//! holds no bulk-memory instruction and the engine refuses one that does,
//! so no single instruction does unbounded work between two epoch checks.
//! The watchdog ending the process stands behind all of this, for time
//! spent in the host's own code.
//!
//! **Interrupts** (REQ-7744 item 3). An entry that runs a script has an
//! earlier deadline too, [`crate::limits::INTERRUPT_TIME_LIMIT`]. QuickJS
//! asks the host at its own checks whether it has passed
//! (`nt.interrupt`), and once it has, throws the script an uncatchable
//! error that unwinds it to the shim: the entry returns as one that threw,
//! marked [`Entry::interrupted`], the module's state whole, and the
//! context goes on. The deadline above, the runaway bound, stays behind it
//! for a script QuickJS does not stop.
//!
//! **Traps** (rule 5 of section 10.1; finding S-09, TODO-7275). Every
//! call into the module, the small ones that allocate and free included,
//! goes through [`Machine::enter`] and so has its own deadline. A trap of
//! any kind, from any of them, stops the container for good: the module's
//! state is then not trusted, and it is never entered again.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use wasmtime::{Caller, Extern, InstancePre, Linker, Memory, Store, StoreLimits, StoreLimitsBuilder, Trap, TypedFunc, UpdateDeadline, WasmParams, WasmResults};

use crate::host::{Host, Payload, Reply};
use crate::limits::{
    CONTAINER_START_LIMIT, CONTEXTS, HOST_COPY_CHECK_BYTES, MAX_ERROR_BYTES, MAX_EVENT_PAYLOAD_BYTES, MAX_HOST_BYTES, MAX_HOST_INTS, MAX_RESULT_BYTES,
    MAX_SCRIPT_BYTES, MAX_WRITE_BYTES, MAX_WRITE_VECTORS, PRELUDE_COMPILE_LIMIT, QUICKJS_HEAP_BYTES, QUICKJS_STACK_BYTES, WASM_MEMORY_BYTES,
};
use protocol::script::{ContextId, FailReason};

use crate::link::Context as _;
use crate::ops::Parts;
use crate::watchdog::Watchdog;

/// The module the host's own functions are imported from.
const NT: &str = "nt";
/// The WASI preview 1 module name.
const WASI: &str = "wasi_snapshot_preview1";
/// The module's imports, each by its module and name: the closed list
/// (the crate's tests compare the module with it).
pub const IMPORTS: [(&str, &str); 8] = [
    (NT, "call"),
    (NT, "check"),
    (NT, "interrupt"),
    (WASI, "clock_time_get"),
    (WASI, "fd_write"),
    (WASI, "fd_close"),
    (WASI, "fd_seek"),
    (WASI, "fd_fdstat_get"),
];
/// WASI's error numbers (wasi-libc `__wasi_errno_t`): success, a bad file
/// descriptor.
const ERRNO_SUCCESS: i32 = 0;
const ERRNO_BADF: i32 = 8;
/// WASI's clocks (`__wasi_clockid_t`): the time of day; the others count
/// from the container's start.
const CLOCK_REALTIME: i32 = 0;
/// The standard output and error descriptors, the only two written to.
const STDOUT: i32 = 1;
const STDERR: i32 = 2;
/// The bytes of one buffer descriptor of `fd_write` (`__wasi_ciovec_t`: a
/// pointer and a length, 32 bits each).
const WRITE_VECTOR_BYTES: usize = 8;
/// The log level engine output is given: a warning.
const ENGINE_LOG_LEVEL: u8 = 3;
/// What a payload is, to the shim and from it (`qjs/shim.c`).
const PAYLOAD_NONE: i32 = 0;
const PAYLOAD_STRING: i32 = 1;
const PAYLOAD_BYTES: i32 = 2;
const PAYLOAD_INTS: i32 = 3;
/// A host call's result words (`qjs/shim.c`): status, what the result is,
/// a whole-number result, the length of a string or byte result.
const RESULT_WORDS: usize = 4;
const STATUS_OK: i32 = 0;
const STATUS_RANGE: i32 = 1;
const STATUS_TYPE: i32 = 2;
const STATUS_ERROR: i32 = 3;
const RESULT_UNDEFINED: i32 = 0;
const RESULT_INT: i32 = 1;
const RESULT_STRING: i32 = 2;
const RESULT_BYTES: i32 = 3;
/// The bits of an entry's result above the dispatch function's own
/// (`qjs/shim.c`): something was thrown and not caught; a promise was
/// rejected and nobody handled it; QuickJS's heap was full.
pub const ENTRY_THREW: i32 = 1 << 8;
/// See [`ENTRY_THREW`].
pub const ENTRY_REJECTED: i32 = 1 << 9;
/// See [`ENTRY_THREW`].
pub const ENTRY_MEMORY: i32 = 1 << 10;
/// What the page's log says of an entry QuickJS interrupted, before where
/// the script stood.
pub const INTERRUPTED: &str = "INTERRUPT_TIME_LIMIT: the script ran past its time limit without returning and was interrupted; that callback or top level was abandoned and the page goes on";
/// The shim's `nt_limit` questions, and what each must answer.
const SHIM_LIMITS: [(i32, usize, &str); 5] = [
    (1, MAX_HOST_INTS + 1, "MAX_HOST_INTS"),
    (2, MAX_RESULT_BYTES, "MAX_RESULT_BYTES"),
    (3, MAX_ERROR_BYTES, "MAX_ERROR_BYTES"),
    (4, HOST_COPY_CHECK_BYTES, "HOST_COPY_CHECK_BYTES"),
    (5, CONTEXTS, "CONTEXTS"),
];
/// The bytes of the scratch space the host keeps in the module's memory
/// for an event's payload and an error's text.
const SCRATCH_BYTES: usize = {
    let step = if MAX_EVENT_PAYLOAD_BYTES > MAX_ERROR_BYTES { MAX_EVENT_PAYLOAD_BYTES } else { MAX_ERROR_BYTES };
    // The network's events are the longest (work package W2).
    if crate::host::web::MAX_NETWORK_EVENT_BYTES > step { crate::host::web::MAX_NETWORK_EVENT_BYTES } else { step }
};
/// The longest name a script is run under, in bytes.
const MAX_SCRIPT_NAME_BYTES: usize = 256;
/// The bytes of a WebAssembly memory page (the WebAssembly Core
/// Specification 2.0, section 4.2.8): a memory grows by whole pages.
const WASM_PAGE_BYTES: usize = 64 * 1024;

/// Why a container was stopped for good.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// An entry ran past its time limit without returning: for a
    /// script's own code the runaway bound, `RUNAWAY_TIME_LIMIT`, which
    /// QuickJS's interrupt at `INTERRUPT_TIME_LIMIT` did not end first
    /// (REQ-7744 item 3). Budgets of time slow the scripts and never stop
    /// them.
    Time,
    /// QuickJS's heap was full, or the container's memory was refused.
    Memory,
    /// The engine's stack limit was passed (`MAX_WASM_STACK_BYTES`).
    Stack,
    /// The module trapped, or the host found its state wrong.
    Trap(String),
    /// The container could not be made: a fault of the module or the
    /// build, not of any script.
    Container(String),
}

impl Stop {
    /// The reason, as the `FAILED` message gives it.
    #[must_use]
    pub const fn reason(&self) -> FailReason {
        match self {
            Self::Time => FailReason::Time,
            Self::Memory => FailReason::Memory,
            Self::Stack => FailReason::Stack,
            Self::Trap(_) | Self::Container(_) => FailReason::Trap,
        }
    }
}

impl core::fmt::Display for Stop {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Time => write!(formatter, "the script ran past its time limit without returning (RUNAWAY_TIME_LIMIT) and was stopped"),
            Self::Memory => write!(formatter, "the script used all the memory it may and was stopped"),
            Self::Stack => write!(formatter, "the script's calls nested past the engine's stack limit and it was stopped"),
            Self::Trap(message) => write!(formatter, "the container trapped and was stopped: {message}"),
            Self::Container(message) => write!(formatter, "the container could not be made: {message}"),
        }
    }
}

impl core::error::Error for Stop {}

/// The host error an import, or the store's epoch callback, returns when
/// the entry's deadline has passed: it ends the call as a trap that
/// [`Machine::enter`] reads as time.
#[derive(Debug)]
struct TimeUp;

impl core::fmt::Display for TimeUp {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(formatter, "the time limit passed")
    }
}

impl core::error::Error for TimeUp {}

/// What the store holds beside the module.
pub struct State {
    /// The container's host: its tables, timers and outputs.
    pub host: Host,
    limits: StoreLimits,
    /// When the entry running now must have ended.
    deadline: Option<Instant>,
    /// When QuickJS is to interrupt the script the entry running now runs;
    /// none for an entry that runs no script.
    interrupt: Option<Instant>,
    /// Whether QuickJS was told to interrupt it.
    interrupted: bool,
    /// Where the shim keeps QuickJS's heap count in the module's memory.
    heap_address: Option<usize>,
}

impl State {
    /// A trap when the entry's deadline has passed.
    fn check_time(&self) -> Result<(), wasmtime::Error> {
        match self.deadline {
            Some(deadline) if crate::clock::passed(deadline) => Err(wasmtime::Error::new(TimeUp)),
            _ => Ok(()),
        }
    }

    /// QuickJS's question at its checks: whether to interrupt the script
    /// (1) or let it run on (0). A trap instead when the entry's own
    /// deadline has passed too.
    fn interrupt_now(&mut self) -> Result<i32, wasmtime::Error> {
        self.check_time()?;
        if self.interrupt.is_some_and(crate::clock::passed) {
            self.interrupted = true;
            return Ok(1);
        }
        Ok(0)
    }
}

/// Reads `length` bytes at `pointer`, or none when they are not all inside `memory`.
fn read(memory: &[u8], pointer: i32, length: usize) -> Option<&[u8]> {
    let start = usize::try_from(u32::from_ne_bytes(pointer.to_ne_bytes())).ok()?;
    memory.get(start..start.checked_add(length)?)
}

/// Writes `bytes` at `pointer`; false when they do not fit.
fn write(memory: &mut [u8], pointer: i32, bytes: &[u8]) -> bool {
    let Ok(start) = usize::try_from(u32::from_ne_bytes(pointer.to_ne_bytes())) else { return false };
    let Some(end) = start.checked_add(bytes.len()) else { return false };
    match memory.get_mut(start..end) {
        Some(target) => {
            target.copy_from_slice(bytes);
            true
        }
        None => false,
    }
}

/// A trap for an import given a pointer or a length outside the module's
/// memory, or a count past its bound: the module is not behaving as the
/// shim does, so its state is not trusted (rule 5).
fn outside(what: &str) -> wasmtime::Error {
    wasmtime::Error::msg(format!("an import was called with {what}"))
}

/// The module's memory and the store's state.
fn memory_of<'a>(caller: &'a mut Caller<'_, State>) -> Result<(&'a mut [u8], &'a mut State), wasmtime::Error> {
    let Some(Extern::Memory(memory)) = caller.get_export("memory") else { return Err(wasmtime::Error::msg("the module exports no memory")) };
    Ok(memory.data_and_store_mut(caller))
}

/// The arguments of the import `nt.call`, as the shim passes them.
struct CallArguments {
    context: i32,
    op: i32,
    ints: i32,
    n_ints: i32,
    payload: i32,
    n_payload: i32,
    payload_kind: i32,
    result: i32,
    out: i32,
    out_capacity: i32,
}

/// The host call (section 10.1): bounds each length before a byte is read
/// from the module's memory, gives the operation to the host, and writes
/// its reply back, bounded too. The clock is read before and after, and
/// for every [`HOST_COPY_CHECK_BYTES`] copied.
fn host_call(caller: &mut Caller<'_, State>, arguments: &CallArguments) -> Result<(), wasmtime::Error> {
    let (data, state) = memory_of(caller)?;
    state.check_time()?;
    let count = usize::try_from(arguments.n_ints).map_err(|_| outside("a negative count of whole numbers"))?;
    if count > MAX_HOST_INTS {
        return Err(outside("more whole numbers than MAX_HOST_INTS"));
    }
    let raw = read(data, arguments.ints, count.saturating_mul(size_of::<i32>())).ok_or_else(|| outside("whole numbers outside its memory"))?;
    let mut numbers = [0_i32; MAX_HOST_INTS];
    for (slot, word) in numbers.iter_mut().zip(raw.as_chunks::<4>().0) {
        *slot = i32::from_le_bytes(*word);
    }
    let numbers = numbers.get(..count).unwrap_or(&[]);
    if let Some(address) = state.heap_address
        && let Some(bytes) = data.get(address..address.saturating_add(size_of::<u32>()))
    {
        state.host.heap_bytes = usize::try_from(u32::from_le_bytes(bytes.try_into().unwrap_or_default())).unwrap_or(usize::MAX);
    }
    let length = usize::try_from(arguments.n_payload).map_err(|_| outside("a negative payload length"))?;
    let reply = if length > MAX_HOST_BYTES {
        // Bound before copying: nothing of the payload is read.
        Reply::Range(format!("MAX_HOST_BYTES: more than {MAX_HOST_BYTES} bytes in one host call"))
    } else {
        let bytes = read(data, arguments.payload, length).ok_or_else(|| outside("a payload outside its memory"))?;
        // The operations read the payload where it lies; the clock is read
        // for each piece of it they may go through.
        for _ in 0..length.checked_div(HOST_COPY_CHECK_BYTES).unwrap_or(0) {
            state.check_time()?;
        }
        let payload = match arguments.payload_kind {
            PAYLOAD_NONE => Payload::None,
            PAYLOAD_STRING => Payload::Text(bytes),
            PAYLOAD_BYTES => Payload::Bytes(bytes),
            PAYLOAD_INTS => Payload::Ints(bytes),
            _ => return Err(outside("a payload of no known kind")),
        };
        // The graphics functions read the clock against the entry's own
        // deadline inside their loops, and a call they stopped there ends
        // the entry as time (DEC-7699 item 10; `crate::graphics`).
        state.host.deadline = state.deadline;
        let reply = state.host.call(arguments.context, arguments.op, numbers, payload);
        if state.host.take_time_up() {
            return Err(wasmtime::Error::new(TimeUp));
        }
        reply
    };
    let capacity = usize::try_from(arguments.out_capacity).unwrap_or(0).min(MAX_RESULT_BYTES);
    let (status, kind, value, bytes): (i32, i32, i32, Vec<u8>) = match reply {
        Reply::Undefined => (STATUS_OK, RESULT_UNDEFINED, 0, Vec::new()),
        Reply::Int(value) => (STATUS_OK, RESULT_INT, value, Vec::new()),
        Reply::Text(text) => (STATUS_OK, RESULT_STRING, 0, text.into_bytes()),
        Reply::Bytes(bytes) => (STATUS_OK, RESULT_BYTES, 0, bytes),
        Reply::Range(message) => (STATUS_RANGE, RESULT_STRING, 0, message.into_bytes()),
        Reply::Type(message) => (STATUS_TYPE, RESULT_STRING, 0, message.into_bytes()),
        Reply::Error(message) => (STATUS_ERROR, RESULT_STRING, 0, message.into_bytes()),
    };
    // A result longer than the shim's buffer is the host's own fault; it
    // is never written past the bound.
    let bytes = bytes.get(..bytes.len().min(capacity)).unwrap_or(&[]);
    for piece in bytes.chunks(HOST_COPY_CHECK_BYTES).skip(1) {
        let _ = piece;
        state.check_time()?;
    }
    if !write(data, arguments.out, bytes) {
        return Err(outside("a result buffer outside its memory"));
    }
    let mut words = [0_u8; RESULT_WORDS * size_of::<i32>()];
    let length = i32::try_from(bytes.len()).unwrap_or(0);
    for (slot, word) in words.as_chunks_mut::<4>().0.iter_mut().zip([status, kind, value, length]) {
        *slot = word.to_le_bytes();
    }
    if !write(data, arguments.result, &words) {
        return Err(outside("result words outside its memory"));
    }
    state.check_time()
}

/// `fd_write`: standard output and error go to the log, and nothing else
/// is written. Bounded by what the log could keep before anything is read
/// (finding S-09 item 1, TODO-7275): at most [`MAX_WRITE_VECTORS`] buffer
/// descriptors and [`MAX_WRITE_BYTES`] bytes, whatever the module names.
fn fd_write(caller: &mut Caller<'_, State>, descriptor: i32, vectors: i32, count: i32, written: i32) -> Result<i32, wasmtime::Error> {
    let (data, state) = memory_of(caller)?;
    state.check_time()?;
    if descriptor != STDOUT && descriptor != STDERR {
        return Ok(ERRNO_BADF);
    }
    let count = usize::try_from(count).map_err(|_| outside("a negative count of buffers"))?.min(MAX_WRITE_VECTORS);
    let table = read(data, vectors, count.saturating_mul(WRITE_VECTOR_BYTES)).ok_or_else(|| outside("buffer descriptors outside its memory"))?;
    let mut text = Vec::new();
    // What the module is told was written: all of every buffer looked at,
    // so that the C library does not come back with the rest.
    let mut taken = 0_u32;
    for pair in table.as_chunks::<WRITE_VECTOR_BYTES>().0 {
        let (pointer, length) = pair.split_at(size_of::<i32>());
        let pointer = i32::from_le_bytes(pointer.try_into().unwrap_or_default());
        let length = u32::from_le_bytes(length.try_into().unwrap_or_default());
        taken = taken.saturating_add(length);
        let room = MAX_WRITE_BYTES.saturating_sub(text.len());
        let wanted = usize::try_from(length).unwrap_or(usize::MAX).min(room);
        let bytes = read(data, pointer, wanted).ok_or_else(|| outside("a buffer outside its memory"))?;
        text.extend_from_slice(bytes);
    }
    for line in String::from_utf8_lossy(&text).lines().filter(|line| !line.trim().is_empty()) {
        state.host.log_line(ENGINE_LOG_LEVEL, None, line);
    }
    if !write(data, written, &taken.to_le_bytes()) {
        return Err(outside("a count outside its memory"));
    }
    state.check_time()?;
    Ok(ERRNO_SUCCESS)
}

/// `clock_time_get`: the clock a script is given, which moves only with
/// the presentation tick (departures D13 and D14), as nanoseconds.
fn clock_time_get(caller: &mut Caller<'_, State>, clock: i32, time: i32) -> Result<i32, wasmtime::Error> {
    let (data, state) = memory_of(caller)?;
    state.check_time()?;
    let now = if clock == CLOCK_REALTIME { state.host.clock_now_ms().saturating_mul(1_000_000) } else { state.host.monotonic_ns() };
    if !write(data, time, &now.to_le_bytes()) {
        return Err(outside("a time outside its memory"));
    }
    Ok(ERRNO_SUCCESS)
}

/// Defines the imports: the host call, the clock check and the WASI calls.
fn link(linker: &mut Linker<State>) -> Result<(), wasmtime::Error> {
    #[expect(clippy::too_many_arguments, reason = "the shim's import takes these ten words")]
    fn call(
        mut caller: Caller<'_, State>,
        context: i32,
        op: i32,
        ints: i32,
        n_ints: i32,
        payload: i32,
        n_payload: i32,
        payload_kind: i32,
        result: i32,
        out: i32,
        out_capacity: i32,
    ) -> Result<(), wasmtime::Error> {
        host_call(&mut caller, &CallArguments { context, op, ints, n_ints, payload, n_payload, payload_kind, result, out, out_capacity })
    }
    linker.func_wrap(NT, "call", call)?;
    linker.func_wrap(NT, "check", |caller: Caller<'_, State>| -> Result<(), wasmtime::Error> { caller.data().check_time() })?;
    linker.func_wrap(NT, "interrupt", |mut caller: Caller<'_, State>| -> Result<i32, wasmtime::Error> { caller.data_mut().interrupt_now() })?;
    linker.func_wrap(WASI, "clock_time_get", |mut caller: Caller<'_, State>, clock: i32, _precision: i64, time: i32| -> Result<i32, wasmtime::Error> {
        clock_time_get(&mut caller, clock, time)
    })?;
    linker.func_wrap(
        WASI,
        "fd_write",
        |mut caller: Caller<'_, State>, descriptor: i32, vectors: i32, count: i32, written: i32| -> Result<i32, wasmtime::Error> {
            fd_write(&mut caller, descriptor, vectors, count, written)
        },
    )?;
    // No file exists: each is refused, with the clock read as for any import.
    linker.func_wrap(WASI, "fd_close", |caller: Caller<'_, State>, _descriptor: i32| -> Result<i32, wasmtime::Error> {
        caller.data().check_time()?;
        Ok(ERRNO_BADF)
    })?;
    linker.func_wrap(
        WASI,
        "fd_seek",
        |caller: Caller<'_, State>, _descriptor: i32, _offset: i64, _whence: i32, _new: i32| -> Result<i32, wasmtime::Error> {
            caller.data().check_time()?;
            Ok(ERRNO_BADF)
        },
    )?;
    linker.func_wrap(WASI, "fd_fdstat_get", |caller: Caller<'_, State>, _descriptor: i32, _stat: i32| -> Result<i32, wasmtime::Error> {
        caller.data().check_time()?;
        Ok(ERRNO_BADF)
    })?;
    Ok(())
}

/// The prelude with one choice of its parts, as QuickJS's bytecode.
type Compiled = (Parts, Arc<[u8]>);

/// The prelude's bytecode for one choice of parts: the program's own,
/// built in and read where it lies, or compiled for the engine and shared.
#[derive(Debug, Clone)]
pub enum PreludeBytecode {
    /// [`PRELUDE_BYTECODE`] or [`PRELUDE_LOCAL_BYTECODE`]: never copied,
    /// so every script host shares its pages with the others.
    Built(&'static [u8]),
    /// Compiled the first time its parts were asked for.
    Compiled(Arc<[u8]>),
}

impl core::ops::Deref for PreludeBytecode {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        match self {
            Self::Built(bytes) => bytes,
            Self::Compiled(bytes) => bytes,
        }
    }
}

/// The name the prelude is compiled under, which its errors' stacks show.
const PRELUDE_NAME: &str = "nt:prelude";

/// The prelude with every part, compiled to QuickJS's bytecode by this
/// module when the browser was built (DEC-7699 item 8, TODO-7704 step 1),
/// so that no process compiles it at run time. QuickJS reads bytecode
/// without checking it (`qjs/shim.c`, `nt_run`), so only this, part of the
/// signed program and the module's own output, is ever given to it, never
/// a channel's. `cargo run -p neoteletext-script --example prelude-bytecode`
/// writes it; the crate's test `the_prelude_bytecode_is_the_prelude_compiled_now`
/// holds it equal to a fresh compilation of the prelude's source, so a
/// change to the source or the module that is not written here fails the
/// gates.
pub const PRELUDE_BYTECODE: &[u8] = include_bytes!("../qjs/nt-prelude.bytecode");

/// The prelude of a context without the network ([`Parts::LOCAL`]),
/// compiled when the browser was built as [`PRELUDE_BYTECODE`] is
/// (TODO-7704 step 2, DEC-7863): `prelude-bytecode local` writes it, and
/// the test `the_prelude_bytecode_is_the_prelude_compiled_now` holds it.
pub const PRELUDE_LOCAL_BYTECODE: &[u8] = include_bytes!("../qjs/nt-prelude-local.bytecode");

/// The engine every container of a process shares: the module, loaded once
/// for the process from the program's own code
/// ([`neoteletext_script_code::loaded`]), and linked once to the imports,
/// so a container starts by instantiating it alone.
#[derive(Clone)]
pub struct Engine {
    /// The module linked to the imports, ready to instantiate.
    instantiable: InstancePre<State>,
    /// How long loading the module and linking it took.
    pub load_time: Duration,
    /// The prelude as QuickJS's bytecode, for each choice of its parts
    /// asked for so far: every clone of the engine shares them.
    preludes: Arc<Mutex<Vec<Compiled>>>,
    /// What maps the shared image of the snapshot over a container's
    /// memory, where this process was given one ([`Engine::sharing`]).
    overlay: Option<SnapshotOverlay>,
}

/// What maps a shared image of the snapshot after the prelude over the
/// region of a container's memory it covers, copy-on-write (TODO-7704's
/// copy-on-write image): given the snapshot's whole memory, a whole number
/// of pages from the memory's start, it leaves there the snapshot's bytes,
/// or fails and leaves zeros or what was there. The script host makes it
/// from the sealed image the broker gives it (`confine::SharedImage`).
pub type SnapshotOverlay = Arc<dyn Fn(&mut [u8]) -> Result<(), String> + Send + Sync>;

impl Engine {
    /// The script engine's module, loaded and linked.
    ///
    /// # Errors
    /// When the module cannot be loaded or linked, which is a fault of the
    /// build or a processor without a feature the compiled code needs.
    pub fn new() -> Result<Self, Stop> {
        let began = Instant::now();
        let loaded = neoteletext_script_code::loaded().map_err(|error| Stop::Container(error.to_owned()))?;
        let mut linker = Linker::new(&loaded.engine);
        link(&mut linker).map_err(|error| Stop::Container(format!("{error:#}")))?;
        let instantiable = linker.instantiate_pre(&loaded.module).map_err(|error| Stop::Container(format!("{error:#}")))?;
        Ok(Self { instantiable, load_time: began.elapsed(), preludes: Arc::default(), overlay: None })
    }

    /// The engine, its containers starting from a shared image of the
    /// snapshot that `overlay` maps, rather than from a copy in each
    /// (TODO-7704): the pages no container writes are then held once for
    /// every process that maps the image. A container whose mapping fails
    /// copies the snapshot as before.
    #[must_use]
    pub fn sharing(mut self, overlay: SnapshotOverlay) -> Self {
        self.overlay = Some(overlay);
        self
    }

    /// The prelude with `parts` as QuickJS's bytecode. With every part, or
    /// every part but the network's, as the script host and the runner open
    /// every context, it is [`PRELUDE_BYTECODE`] or
    /// [`PRELUDE_LOCAL_BYTECODE`], made when the browser was built, read
    /// where it lies in the program and never copied, and nothing is
    /// compiled (TODO-7704 steps 1, 2 and 6). Any other choice of parts, which
    /// only the measurements ask for, is compiled the first time it is
    /// asked for and kept (rdm TODO-7386), once for the engine, in a
    /// container of its own that is then thrown away.
    ///
    /// Either way the bytecode is this module's own output from the source
    /// compiled into this program: nothing of a channel's is in it, no
    /// script can reach it, and it is never read from outside the
    /// program, so it cannot differ from the source the build holds.
    ///
    /// # Errors
    /// When the prelude does not compile, which is a fault of the build.
    pub fn prelude(&self, parts: Parts) -> Result<PreludeBytecode, Stop> {
        match parts {
            Parts::ALL => return Ok(PreludeBytecode::Built(PRELUDE_BYTECODE)),
            Parts::LOCAL => return Ok(PreludeBytecode::Built(PRELUDE_LOCAL_BYTECODE)),
            _ => {}
        }
        // A thread that panicked while holding the list left it whole: an
        // entry is pushed complete or not at all.
        let mut preludes = self.preludes.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, bytecode)) = preludes.iter().find(|(kept, _)| *kept == parts) {
            return Ok(PreludeBytecode::Compiled(Arc::clone(bytecode)));
        }
        let bytecode: Arc<[u8]> = self.compile_prelude(parts)?.into();
        preludes.push((parts, Arc::clone(&bytecode)));
        Ok(PreludeBytecode::Compiled(bytecode))
    }

    /// The prelude with `parts` compiled now, by this module, to QuickJS's
    /// bytecode: what [`PRELUDE_BYTECODE`] must equal for every part, and
    /// what the example `prelude-bytecode` writes it from.
    ///
    /// # Errors
    /// When the prelude does not compile, which is a fault of the build.
    pub fn compile_prelude(&self, parts: Parts) -> Result<Vec<u8>, Stop> {
        let mut machine = Machine::new(self, Host::new(), 0, None)?;
        let deadline = crate::clock::after(PRELUDE_COMPILE_LIMIT);
        machine.open_context(ContextId::Page, 0, deadline)?;
        machine.compile(ContextId::Page, crate::ops::prelude_of(parts).as_bytes(), PRELUDE_NAME, deadline)
    }

    /// The module's imports, each as its module and name.
    #[must_use]
    pub fn imports(&self) -> Vec<(String, String)> {
        self.instantiable.module().imports().map(|import| (import.module().to_owned(), import.name().to_owned())).collect()
    }
}

/// The exports the host calls.
struct Exports {
    alloc: TypedFunc<i32, i32>,
    free: TypedFunc<i32, ()>,
    context_open: TypedFunc<(i32, i64), i32>,
    context_close: TypedFunc<i32, i32>,
    eval: TypedFunc<(i32, i32, i32, i32, i32), i32>,
    compile: TypedFunc<(i32, i32, i32, i32), i32>,
    compiled: TypedFunc<(), i32>,
    run: TypedFunc<(i32, i32, i32), i32>,
    event: TypedFunc<EventArguments, i32>,
    error: TypedFunc<(i32, i32), i32>,
    context_adopt: TypedFunc<(i32, i64), i32>,
    spare_drop: TypedFunc<(), i32>,
    /// `nt_globals_delete(context, names, length)`.
    globals_delete: TypedFunc<(i32, i32, i32), i32>,
}

/// `nt_event`'s arguments: the context, the kind, four whole numbers, the
/// payload's pointer, length and kind.
type EventArguments = (i32, i32, i32, i32, i32, i32, i32, i32, i32);

/// An event's payload, as the host gives it to the module.
#[derive(Debug, Clone, Copy)]
pub enum Given<'a> {
    /// None: `undefined`.
    None,
    /// A string.
    Text(&'a str),
    /// A `Uint8Array`.
    Bytes(&'a [u8]),
    /// An `Int32Array`.
    Ints(&'a [i32]),
}

/// How an entry into a context ended, when the container goes on.
#[derive(Debug, Clone, Default)]
pub struct Entry {
    /// The dispatch function's own bits (see [`crate::ops::DispatchBit`]).
    pub dispatch: i32,
    /// Something was thrown and nobody caught it.
    pub threw: bool,
    /// A promise was rejected and nobody handled it.
    pub rejected: bool,
    /// The first failure's description.
    pub error: Option<String>,
    /// How long it ran on the monotonic clock, host calls included.
    pub elapsed: Duration,
    /// QuickJS interrupted it at its interrupt deadline: the script was
    /// abandoned where it stood, and `threw` is set.
    pub interrupted: bool,
}

/// An entry's two deadlines: when QuickJS is to interrupt the script it
/// runs, and when the entry is stopped whatever it is doing, which stops
/// the container.
#[derive(Clone, Copy, Debug)]
pub struct Deadlines {
    /// When QuickJS interrupts the script; none for no interrupt.
    pub interrupt: Option<Instant>,
    /// When the entry is trapped and the container stopped.
    pub backstop: Option<Instant>,
}

impl Deadlines {
    /// The interrupt `interrupt` from now and the backstop `backstop` from
    /// now, on the scripts' clock.
    #[must_use]
    pub fn after(interrupt: Duration, backstop: Duration) -> Self {
        let now = crate::clock::now();
        Self { interrupt: now.checked_add(interrupt), backstop: now.checked_add(backstop) }
    }
}

impl From<Option<Instant>> for Deadlines {
    /// A backstop alone: the script is never interrupted before it.
    fn from(backstop: Option<Instant>) -> Self {
        Self { interrupt: None, backstop }
    }
}

/// One container: an instance of the module, with its store.
pub struct Machine {
    store: Store<State>,
    memory: Memory,
    exports: Exports,
    /// The host's scratch space in the module's memory.
    scratch: i32,
    stopped: Option<Stop>,
    /// The thread that advances the epoch at each entry's deadline, and
    /// acts if an entry runs on past it.
    watchdog: Watchdog,
    /// How long making the container took: instantiating the module and
    /// starting the C library and QuickJS, or restoring the snapshot.
    pub start_time: Duration,
    /// Whether the snapshot's context, its prelude run, waits for the
    /// container's first context ([`Self::adopt_context`]).
    spare: bool,
    /// Whether the snapshot was mapped from the shared image rather than
    /// copied.
    shared: bool,
}

/// The stop a failed call into the module means.
fn stop_of(error: &wasmtime::Error) -> Stop {
    if error.is::<TimeUp>() {
        return Stop::Time;
    }
    match error.downcast_ref::<Trap>() {
        Some(Trap::StackOverflow) => Stop::Stack,
        Some(Trap::Interrupt) => Stop::Time,
        _ => Stop::Trap(format!("{error:#}")),
    }
}

/// What the store does when the engine's epoch reaches the entry's epoch
/// deadline: the watchdog advanced it, at this entry's deadline or at
/// another container's in the same process. The entry stops if its own
/// deadline has passed, and otherwise runs on to the next advance.
fn at_epoch_deadline(state: &State) -> wasmtime::Result<UpdateDeadline> {
    match state.deadline {
        Some(deadline) if !crate::clock::passed(deadline) => Ok(UpdateDeadline::Continue(EPOCH_TICKS)),
        _ => Err(wasmtime::Error::new(TimeUp)),
    }
}

/// How many advances of the epoch an entry is given: one, the advance the
/// watchdog makes at its deadline.
const EPOCH_TICKS: u64 = 1;

impl Machine {
    /// A new container: instantiates the module and starts the C library
    /// and QuickJS, with local time `zone_minutes` east of UTC. No context
    /// exists yet.
    ///
    /// # Errors
    /// When the container cannot be made.
    pub fn new(engine: &Engine, host: Host, zone_minutes: i16, watchdog: Option<Watchdog>) -> Result<Self, Stop> {
        let began = Instant::now();
        let container = |error: wasmtime::Error| Stop::Container(format!("{error:#}"));
        // A container without the program's watchdog still needs the epoch
        // advanced at its deadlines: one of its own, which ends nothing.
        let watchdog = match watchdog {
            Some(watchdog) => watchdog,
            None => Watchdog::start(|| {}).map_err(|error| Stop::Container(format!("the watchdog thread did not start: {error}")))?,
        };
        // The table needs no bound of its own: without reference types the
        // module has no instruction that grows it (`table.grow` is theirs).
        let limits = StoreLimitsBuilder::new().memory_size(WASM_MEMORY_BYTES).instances(1).memories(1).tables(1).trap_on_grow_failure(false).build();
        let deadline = began.checked_add(CONTAINER_START_LIMIT);
        let mut store =
            Store::new(engine.instantiable.module().engine(), State { host, limits, deadline, interrupt: None, interrupted: false, heap_address: None });
        store.limiter(|state| &mut state.limits);
        store.epoch_deadline_callback(|hook| at_epoch_deadline(hook.data()));
        // Instantiating is an entry like any other: without a copy-on-write
        // image of its memory (always on macOS and Windows) it runs
        // compiled code that checks the epoch, against a fresh store's
        // deadline of zero (measured by work package 0, TODO-7700).
        store.set_epoch_deadline(EPOCH_TICKS);
        let Some(limit) = deadline else { return Err(Stop::Container("the start's deadline is past the clock's range".into())) };
        watchdog.arm(limit);
        let instance = engine.instantiable.instantiate(&mut store);
        watchdog.disarm();
        store.data_mut().deadline = None;
        let instance = instance.map_err(container)?;
        let memory = instance.get_memory(&mut store, "memory").ok_or_else(|| Stop::Container("the module exports no memory".into()))?;
        let initialise = instance.get_typed_func::<(), ()>(&mut store, "_initialize").map_err(container)?;
        let init = instance.get_typed_func::<(i32, i32, i32), i32>(&mut store, "nt_init").map_err(container)?;
        let limit = instance.get_typed_func::<i32, i32>(&mut store, "nt_limit").map_err(container)?;
        let heap = instance.get_typed_func::<(), i32>(&mut store, "nt_heap_address").map_err(container)?;
        let exports = Exports {
            alloc: instance.get_typed_func(&mut store, "nt_alloc").map_err(container)?,
            free: instance.get_typed_func(&mut store, "nt_free").map_err(container)?,
            context_open: instance.get_typed_func(&mut store, "nt_context_open").map_err(container)?,
            context_close: instance.get_typed_func(&mut store, "nt_context_close").map_err(container)?,
            eval: instance.get_typed_func(&mut store, "nt_eval").map_err(container)?,
            compile: instance.get_typed_func(&mut store, "nt_compile").map_err(container)?,
            compiled: instance.get_typed_func(&mut store, "nt_compiled").map_err(container)?,
            run: instance.get_typed_func(&mut store, "nt_run").map_err(container)?,
            event: instance.get_typed_func(&mut store, "nt_event").map_err(container)?,
            error: instance.get_typed_func(&mut store, "nt_error").map_err(container)?,
            context_adopt: instance.get_typed_func(&mut store, "nt_context_adopt").map_err(container)?,
            spare_drop: instance.get_typed_func(&mut store, "nt_spare_drop").map_err(container)?,
            globals_delete: instance.get_typed_func(&mut store, "nt_globals_delete").map_err(container)?,
        };
        let resume = instance.get_typed_func::<(i32, i32, i32), i32>(&mut store, "nt_resume").map_err(container)?;
        let mut machine = Self { store, memory, exports, scratch: 0, stopped: None, watchdog, start_time: Duration::ZERO, spare: false, shared: false };
        let as_container = |stop: Stop| Stop::Container(stop.to_string());
        // From the snapshot when the build made one: the C library and
        // QuickJS already started, and a context with the prelude run set
        // aside for the first context (TODO-7704 step 3).
        let snapshot = neoteletext_script_code::snapshot();
        if let Some(snapshot) = &snapshot {
            machine.restore(snapshot, engine.overlay.as_ref())?;
        } else {
            machine.enter(&initialise, (), deadline).map_err(as_container)?;
        }
        // The module and this host were compiled with the same bounds.
        for (question, expected, name) in SHIM_LIMITS {
            let answer = machine.enter(&limit, question, deadline).map_err(as_container)?;
            if usize::try_from(answer).ok() != Some(expected) {
                return Err(Stop::Container(format!("the module was built with {name} as {answer}, not {expected}")));
            }
        }
        let limits = (QUICKJS_HEAP_BYTES, QUICKJS_STACK_BYTES, i32::from(zone_minutes));
        let started = if snapshot.is_some() { machine.enter(&resume, limits, deadline) } else { machine.enter(&init, limits, deadline) };
        let started = started.map_err(as_container)?;
        if started != 0 {
            return Err(Stop::Container(format!("QuickJS did not start ({started})")));
        }
        machine.spare = snapshot.is_some();
        let address = machine.enter(&heap, (), deadline).map_err(as_container)?;
        machine.store.data_mut().heap_address = usize::try_from(address).ok();
        let scratch = i32::try_from(SCRATCH_BYTES).map_err(|_| Stop::Container("the scratch space is too large".into()))?;
        let alloc = machine.exports.alloc.clone();
        machine.scratch = machine.enter(&alloc, scratch, deadline).map_err(as_container)?;
        if machine.scratch == 0 {
            return Err(Stop::Container("the module has no room for the host's scratch space".into()));
        }
        machine.start_time = began.elapsed();
        Ok(machine)
    }

    /// Writes the snapshot over the fresh instance's memory, grown to the
    /// snapshot's size: the memory as the prelude left it at build time.
    /// Mapped from the shared image by `overlay` where there is one, and
    /// otherwise, or if that fails, copied: the runs are written over zeros,
    /// so they give the same memory over a fresh instance's or over the
    /// zeros a failed mapping may leave.
    fn restore(&mut self, snapshot: &neoteletext_script_code::Snapshot<'_>, overlay: Option<&SnapshotOverlay>) -> Result<(), Stop> {
        let failed = |what: &str| Stop::Container(format!("the snapshot could not be restored: {what}"));
        let have = self.memory.data_size(&self.store);
        let pages = snapshot.memory_bytes.saturating_sub(have).div_ceil(WASM_PAGE_BYTES);
        if pages > 0 {
            let pages = u64::try_from(pages).map_err(|_| failed("its memory is too large"))?;
            self.memory.grow(&mut self.store, pages).map_err(|error| failed(&format!("{error:#}")))?;
        }
        let data = self.memory.data_mut(&mut self.store);
        if let Some(overlay) = overlay
            && let Some(region) = data.get_mut(..snapshot.memory_bytes)
            && overlay(region).is_ok()
        {
            self.shared = true;
            return Ok(());
        }
        for (offset, bytes) in snapshot.runs() {
            let place = offset.checked_add(bytes.len()).and_then(|end| data.get_mut(offset..end)).ok_or_else(|| failed("a run lies outside the memory"))?;
            place.copy_from_slice(bytes);
        }
        Ok(())
    }

    /// Whether the snapshot was mapped from a shared image rather than
    /// copied (TODO-7704).
    #[must_use]
    pub const fn snapshot_shared(&self) -> bool {
        self.shared
    }

    /// Whether the snapshot's context waits for the container's first
    /// context: it has the prelude with every part run, and nothing else.
    #[must_use]
    pub const fn has_spare(&self) -> bool {
        self.spare
    }

    /// Makes the snapshot's context context `context`, its `Math.random`
    /// seeded again with `seed` before any of the page's code runs, so
    /// that no two containers draw the snapshot's numbers (finding S-13;
    /// TODO-7704 step 3). A snapshot starts only a container's first
    /// context: there is one context in it, taken here once.
    ///
    /// # Errors
    /// The stop, when the container is or becomes stopped or there is no
    /// such context.
    pub fn adopt_context(&mut self, context: ContextId, seed: i64, deadline: Option<Instant>) -> Result<(), Stop> {
        if !self.spare {
            return Err(Stop::Container("no context waits in the snapshot".into()));
        }
        self.spare = false;
        let made = self.enter(&self.exports.context_adopt.clone(), (context.number(), seed), deadline)?;
        if made == 0 {
            return Ok(());
        }
        let stop = Stop::Trap(format!("the module refused the snapshot's context ({made})"));
        self.stopped = Some(stop.clone());
        Err(stop)
    }

    /// Deletes `names` from context `context`'s global object, as
    /// `delete globalThis[name]` would, with no script compiled: the
    /// network's globals of a context from the snapshot without the
    /// network (DEC-7863, TODO-7704). The names are the host's own, held
    /// in the host's scratch space.
    ///
    /// # Errors
    /// The stop, when the container is or becomes stopped, or a name
    /// could not be deleted, which is a fault of the build.
    pub fn delete_globals(&mut self, context: ContextId, names: &[&str], deadline: Option<Instant>) -> Result<(), Stop> {
        let list: Vec<u8> = names.iter().flat_map(|name| name.bytes().chain([0])).collect();
        if list.len() > SCRATCH_BYTES || names.iter().any(|name| name.is_empty() || name.contains('\0')) {
            return Err(Stop::Container("the globals to delete do not fit the host's scratch space".into()));
        }
        let length = i32::try_from(list.len()).map_err(|_| Stop::Container("too many globals to delete".into()))?;
        self.put(self.scratch, &list)?;
        let deleted = self.enter(&self.exports.globals_delete.clone(), (context.number(), self.scratch, length), deadline)?;
        if deleted == 0 {
            return Ok(());
        }
        let stop = Stop::Container(format!("the module could not delete the globals ({deleted})"));
        self.stopped = Some(stop.clone());
        Err(stop)
    }

    /// Frees the snapshot's context, for a container whose first context
    /// is opened with other parts of the prelude.
    ///
    /// # Errors
    /// The stop, when the container is or becomes stopped.
    pub fn drop_spare(&mut self, deadline: Option<Instant>) -> Result<(), Stop> {
        if self.spare {
            self.spare = false;
            self.enter(&self.exports.spare_drop.clone(), (), deadline)?;
        }
        Ok(())
    }

    /// Calls `function` with `parameters` under `deadline`, with an epoch
    /// deadline of one advance: the watchdog is told of the deadline
    /// first, advances the epoch when it passes, and is told of the return
    /// after. Every call into the module is made here, so every one is
    /// bounded and any trap from any one stops the container for good.
    ///
    /// # Errors
    /// The stop, which is also kept: the container is not entered again.
    fn enter<P: WasmParams, R: WasmResults>(&mut self, function: &TypedFunc<P, R>, parameters: P, deadline: Option<Instant>) -> Result<R, Stop> {
        if let Some(stop) = &self.stopped {
            return Err(stop.clone());
        }
        let result = self.bounded(function, parameters, deadline);
        self.store.data_mut().deadline = None;
        self.watchdog.disarm();
        if let Err(stop) = &result {
            self.stopped = Some(stop.clone());
        }
        result
    }

    /// [`Self::enter`] for an entry that runs a script: QuickJS is told to
    /// interrupt it at `deadlines.interrupt`. Whether it was, beside the
    /// result.
    fn enter_script<P: WasmParams, R: WasmResults>(&mut self, function: &TypedFunc<P, R>, parameters: P, deadlines: Deadlines) -> (Result<R, Stop>, bool) {
        let state = self.store.data_mut();
        state.interrupt = deadlines.interrupt;
        state.interrupted = false;
        let result = self.enter(function, parameters, deadlines.backstop);
        let state = self.store.data_mut();
        state.interrupt = None;
        (result, core::mem::take(&mut state.interrupted))
    }

    fn bounded<P: WasmParams, R: WasmResults>(&mut self, function: &TypedFunc<P, R>, parameters: P, deadline: Option<Instant>) -> Result<R, Stop> {
        let Some(deadline) = deadline else { return Err(Stop::Time) };
        if crate::clock::passed(deadline) {
            return Err(Stop::Time);
        }
        self.store.data_mut().deadline = Some(deadline);
        self.store.set_epoch_deadline(EPOCH_TICKS);
        self.watchdog.arm(deadline);
        function.call(&mut self.store, parameters).map_err(|error| stop_of(&error))
    }

    /// The host.
    pub fn host(&mut self) -> &mut Host {
        &mut self.store.data_mut().host
    }

    /// The host, to read.
    #[must_use]
    pub fn host_ref(&self) -> &Host {
        &self.store.data().host
    }

    /// Why the container was stopped, if it was.
    #[must_use]
    pub const fn stopped(&self) -> Option<&Stop> {
        self.stopped.as_ref()
    }

    /// Stops the container for good, for a reason the host found itself
    /// (a budget passed).
    pub fn stop(&mut self, stop: Stop) {
        self.stopped.get_or_insert(stop);
    }

    /// The bytes of the container's linear memory.
    #[must_use]
    pub fn linear_bytes(&self) -> usize {
        self.memory.data_size(&self.store)
    }

    /// QuickJS's heap in use, read from the module's memory.
    #[must_use]
    pub fn heap_bytes(&self) -> usize {
        let Some(address) = self.store.data().heap_address else { return 0 };
        let data = self.memory.data(&self.store);
        data.get(address..address.saturating_add(size_of::<u32>()))
            .map_or(0, |bytes| usize::try_from(u32::from_le_bytes(bytes.try_into().unwrap_or_default())).unwrap_or(0))
    }

    /// Writes `bytes` into the module's memory at `pointer`.
    fn put(&mut self, pointer: i32, bytes: &[u8]) -> Result<(), Stop> {
        if write(self.memory.data_mut(&mut self.store), pointer, bytes) {
            Ok(())
        } else {
            let stop = Stop::Trap("the module's memory is too small for what the host gives it".into());
            self.stopped = Some(stop.clone());
            Err(stop)
        }
    }

    /// Makes context `context`, its `Math.random` seeded with `seed`.
    ///
    /// # Errors
    /// The stop, when the container is or becomes stopped.
    pub fn open_context(&mut self, context: ContextId, seed: i64, deadline: Option<Instant>) -> Result<(), Stop> {
        let made = self.enter(&self.exports.context_open.clone(), (context.number(), seed), deadline)?;
        if made == 0 {
            return Ok(());
        }
        // QuickJS could not make a realm: its heap is full.
        let stop = if made == -4 || made == -5 { Stop::Memory } else { Stop::Trap(format!("the module refused to make the context ({made})")) };
        self.stopped = Some(stop.clone());
        Err(stop)
    }

    /// Ends context `context`: its realm is freed and the collector run.
    ///
    /// # Errors
    /// The stop, when the container is or becomes stopped.
    pub fn close_context(&mut self, context: ContextId, deadline: Option<Instant>) -> Result<(), Stop> {
        self.enter(&self.exports.context_close.clone(), context.number(), deadline).map(|_| ())
    }

    /// Reads an entry's result: its bits, and the error the shim kept.
    fn finish(&mut self, bits: i32, began: Instant, interrupted: bool, deadline: Option<Instant>) -> Result<Entry, Stop> {
        if bits < 0 {
            let stop = Stop::Trap(format!("the module refused the entry ({bits})"));
            self.stopped = Some(stop.clone());
            return Err(stop);
        }
        let mut entry = Entry {
            dispatch: bits & 0xFF,
            threw: bits & ENTRY_THREW != 0,
            rejected: bits & ENTRY_REJECTED != 0,
            error: None,
            elapsed: Duration::ZERO,
            interrupted,
        };
        if entry.threw || entry.rejected {
            let capacity = i32::try_from(MAX_ERROR_BYTES.min(SCRATCH_BYTES)).unwrap_or(0);
            let length = self.enter(&self.exports.error.clone(), (self.scratch, capacity), deadline)?;
            let length = usize::try_from(length).unwrap_or(0).min(MAX_ERROR_BYTES);
            entry.error = read(self.memory.data(&self.store), self.scratch, length).map(|bytes| String::from_utf8_lossy(bytes).into_owned());
        }
        if interrupted {
            // What QuickJS threw names no limit: the log says which, with
            // where the script stood.
            entry.threw = true;
            let at = entry.error.take().unwrap_or_default();
            entry.error = Some(format!("{INTERRUPTED}\n{at}"));
        }
        entry.elapsed = crate::clock::since(began);
        if bits & ENTRY_MEMORY != 0 {
            // QuickJS's heap was full during the entry: the memory limit
            // was passed, and the container is stopped for good.
            self.stopped = Some(Stop::Memory);
            return Err(Stop::Memory);
        }
        Ok(entry)
    }

    /// Runs `source` in `context` as a classic script named `name`, in
    /// strict mode when `strict`, to end before `deadline`.
    ///
    /// # Errors
    /// The stop, when the container is or becomes stopped. A script that
    /// throws is not a stop: the entry says so.
    pub fn eval(&mut self, context: ContextId, source: &[u8], name: &str, strict: bool, deadlines: impl Into<Deadlines>) -> Result<Entry, Stop> {
        let deadlines = deadlines.into();
        let deadline = deadlines.backstop;
        let began = crate::clock::now();
        if source.len() > MAX_SCRIPT_BYTES {
            return Err(Stop::Trap("a script longer than MAX_SCRIPT_BYTES was given to the container".into()));
        }
        let name = name.get(..name.len().min(MAX_SCRIPT_NAME_BYTES)).unwrap_or("script");
        let length = i32::try_from(source.len()).unwrap_or(0);
        let name_length = i32::try_from(name.len()).unwrap_or(0);
        // The source and its name, each with a NUL after it.
        let code = self.enter(&self.exports.alloc.clone(), length.saturating_add(1), deadline)?;
        let label = self.enter(&self.exports.alloc.clone(), name_length.saturating_add(1), deadline)?;
        if code == 0 || label == 0 {
            self.stopped = Some(Stop::Memory);
            return Err(Stop::Memory);
        }
        self.put(code, source)?;
        self.put(code.saturating_add(length), &[0])?;
        self.put(label, name.as_bytes())?;
        self.put(label.saturating_add(name_length), &[0])?;
        let (bits, interrupted) = self.enter_script(&self.exports.eval.clone(), (context.number(), code, length, label, i32::from(strict)), deadlines);
        let bits = bits?;
        self.enter(&self.exports.free.clone(), code, deadline)?;
        self.enter(&self.exports.free.clone(), label, deadline)?;
        self.finish(bits, began, interrupted, deadline)
    }

    /// Compiles `source` in `context` as a classic script named `name`,
    /// without running it, and gives its bytecode: the engine's own
    /// prelude and nothing else ([`Engine::prelude`]).
    fn compile(&mut self, context: ContextId, source: &[u8], name: &str, deadline: Option<Instant>) -> Result<Vec<u8>, Stop> {
        let failed = |what: &str| Stop::Container(format!("the prelude did not compile: {what}"));
        let length = i32::try_from(source.len()).map_err(|_| failed("it is too long"))?;
        let name_length = i32::try_from(name.len()).map_err(|_| failed("its name is too long"))?;
        // The source and its name, each with a NUL after it.
        let code = self.enter(&self.exports.alloc.clone(), length.saturating_add(1), deadline)?;
        let label = self.enter(&self.exports.alloc.clone(), name_length.saturating_add(1), deadline)?;
        if code == 0 || label == 0 {
            return Err(failed("the module has no room for it"));
        }
        self.put(code, source)?;
        self.put(code.saturating_add(length), &[0])?;
        self.put(label, name.as_bytes())?;
        self.put(label.saturating_add(name_length), &[0])?;
        let written = self.enter(&self.exports.compile.clone(), (context.number(), code, length, label), deadline)?;
        let address = self.enter(&self.exports.compiled.clone(), (), deadline)?;
        let bytecode = usize::try_from(written).ok().filter(|length| *length > 0).and_then(|length| read(self.memory.data(&self.store), address, length));
        if let Some(bytecode) = bytecode {
            return Ok(bytecode.to_vec());
        }
        let capacity = i32::try_from(MAX_ERROR_BYTES.min(SCRATCH_BYTES)).unwrap_or(0);
        let length = usize::try_from(self.enter(&self.exports.error.clone(), (self.scratch, capacity), deadline)?).unwrap_or(0).min(MAX_ERROR_BYTES);
        let error = read(self.memory.data(&self.store), self.scratch, length).map(String::from_utf8_lossy).unwrap_or_default();
        Err(failed(&error))
    }

    /// Runs in `context` the bytecode [`Engine::prelude`] gave, to end
    /// before `deadline`. The crate's own: QuickJS does not check the
    /// bytecode it reads, so nothing but what the engine compiled itself
    /// is ever given to it.
    pub(crate) fn run(&mut self, context: ContextId, bytecode: &[u8], deadlines: impl Into<Deadlines>) -> Result<Entry, Stop> {
        let deadlines = deadlines.into();
        let deadline = deadlines.backstop;
        let began = crate::clock::now();
        let length = i32::try_from(bytecode.len()).map_err(|_| Stop::Container("the prelude's bytecode is too long".into()))?;
        let code = self.enter(&self.exports.alloc.clone(), length, deadline)?;
        if code == 0 {
            self.stopped = Some(Stop::Memory);
            return Err(Stop::Memory);
        }
        self.put(code, bytecode)?;
        let (bits, interrupted) = self.enter_script(&self.exports.run.clone(), (context.number(), code, length), deadlines);
        let bits = bits?;
        self.enter(&self.exports.free.clone(), code, deadline)?;
        self.finish(bits, began, interrupted, deadline)
    }

    /// Gives `context` one event, to end before `deadline`.
    ///
    /// # Errors
    /// The stop, when the container is or becomes stopped. A handler that
    /// throws is not a stop: the entry says so.
    pub fn event(&mut self, context: ContextId, kind: i32, numbers: [i32; 4], payload: Given<'_>, deadlines: impl Into<Deadlines>) -> Result<Entry, Stop> {
        let deadlines = deadlines.into();
        let began = crate::clock::now();
        let mut words = Vec::new();
        let (bytes, payload_kind): (&[u8], i32) = match payload {
            Given::None => (&[], PAYLOAD_NONE),
            Given::Text(text) => (text.as_bytes(), PAYLOAD_STRING),
            Given::Bytes(bytes) => (bytes, PAYLOAD_BYTES),
            Given::Ints(ints) => {
                words.extend(ints.iter().flat_map(|word| word.to_le_bytes()));
                (&words, PAYLOAD_INTS)
            }
        };
        // A payload longer than the scratch space is cut: the link's
        // bounds keep one from arriving.
        let bytes = bytes.get(..bytes.len().min(SCRATCH_BYTES)).unwrap_or(&[]);
        self.put(self.scratch, bytes)?;
        let [a, b, c, d] = numbers;
        let length = i32::try_from(bytes.len()).unwrap_or(0);
        let (bits, interrupted) =
            self.enter_script(&self.exports.event.clone(), (context.number(), kind, a, b, c, d, self.scratch, length, payload_kind), deadlines);
        self.finish(bits?, began, interrupted, deadlines.backstop)
    }
}

/// An engine that compiles a module when it is given one: only for the
/// tests and fuzz targets that give the imports a module of their own
/// ([`Probe`]), never in a program that runs scripts, which links no
/// compiler (DEC-7699 item 4; the feature `compiler`). Its settings are
/// the container's, so what it refuses a container's would.
///
/// # Errors
/// When the engine cannot be made.
#[cfg(feature = "compiler")]
fn compiling_engine() -> Result<&'static wasmtime::Engine, Stop> {
    static ENGINE: std::sync::OnceLock<Result<wasmtime::Engine, String>> = std::sync::OnceLock::new();
    ENGINE
        .get_or_init(|| wasmtime::Engine::new(&neoteletext_script_code::config()).map_err(|error| format!("{error:#}")))
        .as_ref()
        .map_err(|error| Stop::Container(error.clone()))
}

/// `module` compiled as the container's module is, at build time: for the
/// tests of what the engine refuses.
///
/// # Errors
/// What the engine refused, as a container that could not be made.
#[cfg(feature = "compiler")]
pub fn compile(module: &[u8]) -> Result<wasmtime::Module, Stop> {
    wasmtime::Module::new(compiling_engine()?, module).map_err(|error| Stop::Container(format!("{error:#}")))
}

/// The imports alone, over a memory of the caller's making: the module of
/// [`crate::probe::forwarder`], each of whose exports passes its
/// arguments straight to an import. What a module that has been taken
/// over could ask of the host, for the tests and the fuzz target of the
/// imports (finding S-09 item 5, TODO-7275).
#[cfg(feature = "compiler")]
pub struct Probe {
    store: Store<State>,
    instance: wasmtime::Instance,
}

#[cfg(feature = "compiler")]
impl Probe {
    /// A probe whose memory is `pages` pages, starting as `image`.
    ///
    /// # Errors
    /// When the forwarding module does not compile or start.
    pub fn new(image: &[u8], pages: usize, host: Host) -> Result<Self, Stop> {
        let container = |error: wasmtime::Error| Stop::Container(format!("{error:#}"));
        let module = compile(&crate::probe::forwarder(image, pages))?;
        let limits = StoreLimitsBuilder::new().memory_size(WASM_MEMORY_BYTES).instances(1).memories(1).tables(1).build();
        let mut store = Store::new(module.engine(), State { host, limits, deadline: None, interrupt: None, interrupted: false, heap_address: None });
        store.limiter(|state| &mut state.limits);
        // The forwarder has no loop: its calls are bounded by the imports'
        // own clock checks, and this engine's epoch is never advanced.
        store.set_epoch_deadline(EPOCH_TICKS);
        let mut linker = Linker::new(module.engine());
        link(&mut linker).map_err(container)?;
        let instance = linker.instantiate(&mut store, &module).map_err(container)?;
        Ok(Self { store, instance })
    }

    /// Calls the import numbered `import` in [`IMPORTS`] with `arguments`
    /// (each cut to the width its parameter has; missing ones are 0),
    /// to end within `limit`. The import's result, if it has one.
    ///
    /// # Errors
    /// The stop the call would be for a container: a trap, or time.
    pub fn call(&mut self, import: usize, arguments: &[i64], limit: Duration) -> Result<Option<i32>, Stop> {
        let Some((from, what)) = IMPORTS.get(import) else { return Err(Stop::Container("no such import".into())) };
        let Some((parameters, results)) = crate::probe::SIGNATURES.get(import) else { return Err(Stop::Container("no such import".into())) };
        let function =
            self.instance.get_func(&mut self.store, &format!("{from}.{what}")).ok_or_else(|| Stop::Container("the forwarder lacks an export".into()))?;
        let values: Vec<wasmtime::Val> = (0..parameters.len())
            .map(|index| {
                let value = arguments.get(index).copied().unwrap_or(0);
                if crate::probe::is_wide(import, index) {
                    wasmtime::Val::I64(value)
                } else {
                    wasmtime::Val::I32(i32::from_ne_bytes(value.to_ne_bytes().first_chunk::<4>().copied().unwrap_or_default()))
                }
            })
            .collect();
        let mut out = vec![wasmtime::Val::I32(0); results.len()];
        self.store.data_mut().deadline = crate::clock::after(limit);
        let called = function.call(&mut self.store, &values, &mut out);
        self.store.data_mut().deadline = None;
        called.map_err(|error| stop_of(&error))?;
        Ok(out.first().and_then(wasmtime::Val::i32))
    }

    /// The probe's memory.
    pub fn memory(&mut self) -> &mut [u8] {
        match self.instance.get_memory(&mut self.store, "memory") {
            Some(memory) => memory.data_mut(&mut self.store),
            None => &mut [],
        }
    }

    /// The host.
    pub fn host(&mut self) -> &mut Host {
        &mut self.store.data_mut().host
    }
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, clippy::unwrap_used, clippy::indexing_slicing, reason = "tests")]
mod tests {
    use super::*;

    fn machine() -> Machine {
        Machine::new(&Engine::new().unwrap(), Host::new(), 0, None).unwrap()
    }

    fn soon() -> Option<Instant> {
        Instant::now().checked_add(Duration::from_secs(1))
    }

    /// Section 10.1 rule 5; finding S-09 items 2 and 3 (TODO-7275): a trap
    /// from any call into the module, `nt_free` included, stops the
    /// container for good, and it is never entered again. The spike
    /// ignored `free`'s traps (`let _ = self.exports.free.call(...)`).
    #[test]
    fn a_trap_in_free_stops_the_container_for_good() {
        let mut machine = machine();
        // A pointer far outside the module's memory: the allocator reads
        // the block's header there, out of bounds, and the code traps.
        let freed = machine.enter(&machine.exports.free.clone(), i32::from_ne_bytes(0xFFFF_FF00_u32.to_ne_bytes()), soon());
        assert!(matches!(freed, Err(Stop::Trap(_))), "{freed:?}");
        assert!(matches!(machine.stopped(), Some(Stop::Trap(_))));
        // Never entered again: every later call answers the same stop
        // without running anything.
        let again = machine.enter(&machine.exports.alloc.clone(), 16, soon());
        assert_eq!(again.err(), machine.stopped().cloned());
        assert!(matches!(machine.open_context(ContextId::Page, 1, soon()), Err(Stop::Trap(_))));
        assert!(matches!(machine.eval(ContextId::Page, b"1", "x", true, soon()), Err(Stop::Trap(_))));
    }

    /// The same for `nt_alloc`: an allocation the container's memory cap
    /// refuses is not a trap (it answers null), but a call past its
    /// deadline is a stop like any other.
    #[test]
    fn a_small_call_past_its_deadline_stops_the_container() {
        let mut machine = machine();
        let past = Instant::now().checked_sub(Duration::from_millis(1));
        assert_eq!(machine.enter(&machine.exports.alloc.clone(), 16, past).err(), Some(Stop::Time));
        assert_eq!(machine.stopped(), Some(&Stop::Time));
    }

    /// Section 3.2 rule 5(a); TODO-7285 item 1: the engine refuses a
    /// module that holds a bulk-memory instruction, whatever the build
    /// script's own check said. The container's module is compiled at
    /// build time with the same settings, so such a module would fail
    /// the build.
    #[test]
    fn a_module_with_a_bulk_memory_instruction_is_refused() {
        let refused = compile(&crate::probe::bulk_memory_module());
        let Err(Stop::Container(message)) = refused else { panic!("the module was accepted") };
        assert!(message.contains("bulk memory"), "{message}");
    }

    /// DEC-7256 item 4, as rebuilt: the module imports exactly the closed
    /// list, so nothing else of the host can be reached from it.
    #[test]
    fn the_module_imports_exactly_the_closed_list() {
        let found = Engine::new().unwrap().imports();
        let expected: Vec<(String, String)> = IMPORTS.iter().map(|(from, what)| ((*from).to_owned(), (*what).to_owned())).collect();
        let mut sorted = (found.clone(), expected.clone());
        sorted.0.sort();
        sorted.1.sort();
        assert_eq!(sorted.0, sorted.1, "the module imports {found:?}");
    }

    /// A machine with its page context open.
    fn opened() -> Machine {
        let mut machine = machine();
        machine.open_context(ContextId::Page, 1, soon()).unwrap();
        machine
    }

    /// DEC-7699 item 6: a loop that never calls the host, which no host
    /// clock check can see, is stopped for time by the epoch the watchdog
    /// advances at its deadline, within `TIME_CHECK_MARGIN` of it, and the
    /// container stays stopped.
    #[test]
    fn a_loop_in_compiled_code_is_stopped_by_the_epoch_at_its_deadline() {
        let mut machine = opened();
        let limit = Duration::from_millis(50);
        let began = Instant::now();
        let ran = machine.eval(ContextId::Page, b"for (;;) {}", "loop", true, crate::clock::after(limit));
        let took = began.elapsed();
        assert_eq!(ran.err(), Some(Stop::Time));
        assert!(took >= limit && took <= limit + crate::limits::TIME_CHECK_MARGIN, "stopped after {took:?}");
        assert_eq!(machine.stopped(), Some(&Stop::Time));
    }

    /// The epoch is the process's one engine's, so the watchdog of one
    /// container advances it under every other container running then. A
    /// container whose own deadline has not passed runs on: here one
    /// thread's loop is stopped at 30 ms while another's work of about
    /// 200 ms, with a second to do it in, finishes whole.
    #[test]
    fn another_containers_deadline_does_not_stop_a_container_with_time_left() {
        let worker = std::thread::spawn(|| {
            let mut machine = opened();
            let source = b"let n = 0; for (let i = 0; i < 3e6; i++) { n += i % 7; }";
            let ran = machine.eval(ContextId::Page, source, "work", true, crate::clock::after(Duration::from_secs(10)));
            (ran.map(|entry| entry.threw), machine.stopped().cloned())
        });
        for _ in 0..5 {
            let mut machine = opened();
            let ran = machine.eval(ContextId::Page, b"for (;;) {}", "loop", true, crate::clock::after(Duration::from_millis(30)));
            assert_eq!(ran.err(), Some(Stop::Time));
        }
        let (ran, stopped) = worker.join().unwrap();
        assert_eq!(ran, Ok(false));
        assert_eq!(stopped, None);
    }

    /// A container made by `engine`, its page context opened with `seed`
    /// from the snapshot or by running the prelude, and what its
    /// `Math.random` drew first.
    /// DEC-7863, TODO-7704: the host deletes the network's globals from a
    /// context from the snapshot itself, by the module's
    /// `nt_globals_delete`, with no script compiled: every name given is
    /// gone and the rest stay; a name that cannot be deleted (`NaN` is not
    /// configurable) stops the container rather than leave it there.
    #[test]
    fn the_host_deletes_globals_without_a_script() {
        let mut machine = machine();
        machine.adopt_context(ContextId::Page, 1, soon()).unwrap();
        machine.delete_globals(ContextId::Page, &["fetch", "WebSocket"], soon()).unwrap();
        let entry = machine.eval(ContextId::Page, b"throw [typeof fetch, typeof WebSocket, typeof TextDecoder].join()", "left", true, soon()).unwrap();
        assert_eq!(entry.error.as_deref(), Some("a string was thrown: undefined,undefined,function"));
        assert!(matches!(machine.delete_globals(ContextId::Page, &["NaN"], soon()), Err(Stop::Container(_))));
    }

    /// REQ-8165: an error names the line the developer console's Source
    /// tab numbers it: the third, whether the lines end in a line feed, a
    /// carriage return and line feed, or a carriage return alone.
    #[test]
    fn an_error_names_the_line_the_source_tab_numbers() {
        for ending in ["\n", "\r\n", "\r"] {
            let mut machine = machine();
            machine.adopt_context(ContextId::Page, 1, soon()).unwrap();
            let source = ["let a = 1;", "let b = 2;", "throw new Error('third');"].join(ending);
            let entry = machine.eval(ContextId::Page, source.as_bytes(), "page.js", true, soon()).unwrap();
            let error = entry.error.unwrap_or_default();
            assert!(error.contains("page.js:3:"), "{ending:?}: {error}");
        }
    }

    fn draws(engine: &Engine, seed: i64, from_snapshot: bool) -> String {
        let mut machine = Machine::new(engine, Host::new(), 0, None).unwrap();
        assert!(machine.has_spare(), "the build made no snapshot after the prelude");
        if from_snapshot {
            machine.adopt_context(ContextId::Page, seed, soon()).unwrap();
        } else {
            machine.drop_spare(soon()).unwrap();
            machine.open_context(ContextId::Page, seed, soon()).unwrap();
        }
        let entry = machine.eval(ContextId::Page, b"throw [Math.random(), Math.random(), Math.random()].join()", "draw", true, soon()).unwrap();
        entry.error.unwrap()
    }

    /// TODO-7704 step 3 (b); the security review's finding S-13: every
    /// container restored from the one snapshot starts with the image's
    /// `Math.random` state, so the host seeds each again before any page
    /// code runs. Two containers from one image draw different numbers,
    /// the same seed draws the same, and a context from the snapshot draws
    /// exactly what a context made afresh with its seed draws: the image's
    /// own seed is gone.
    #[test]
    fn two_containers_from_one_snapshot_draw_different_numbers() {
        let engine = Engine::new().unwrap();
        let (first, second) = (draws(&engine, 11, true), draws(&engine, 12, true));
        assert!(first.starts_with("a string was thrown: 0."), "{first}");
        assert_ne!(first, second, "two containers from one snapshot drew the same numbers");
        assert_eq!(first, draws(&engine, 11, true));
        assert_eq!(first, draws(&engine, 11, false), "a context from the snapshot draws other numbers than one made with its seed");
    }

    /// TODO-7704 step 3: the build made the snapshot, and a container's
    /// first context starts from it with the prelude already run, and
    /// only its first: the snapshot holds one context.
    #[test]
    fn the_snapshot_was_made_from_the_prelude() {
        assert!(neoteletext_script_code::snapshot().is_some(), "the build left the snapshot empty: write the prelude's bytecode again");
        let mut machine = machine();
        assert!(machine.has_spare());
        machine.adopt_context(ContextId::Channel, 1, soon()).unwrap();
        let entry = machine.eval(ContextId::Channel, b"throw typeof nt + typeof fetch + typeof Math.random", "check", true, soon()).unwrap();
        assert_eq!(entry.error.as_deref(), Some("a string was thrown: objectfunctionfunction"));
        assert!(!machine.has_spare());
        assert!(machine.adopt_context(ContextId::Page, 2, soon()).is_err(), "a second context was started from the snapshot");
    }

    /// TODO-7704 step 1: the prelude's bytecode the program holds is what
    /// the module makes of the prelude's source now, byte for byte, and is
    /// what the engine gives every context. A change to the prelude, to the
    /// operations and bounds it is given, or to the module fails here until
    /// the bytecode is written again (the example `prelude-bytecode`).
    #[test]
    fn the_prelude_bytecode_is_the_prelude_compiled_now() {
        let engine = Engine::new().unwrap();
        for (parts, held, file, argument) in
            [(Parts::ALL, PRELUDE_BYTECODE, "nt-prelude.bytecode", ""), (Parts::LOCAL, PRELUDE_LOCAL_BYTECODE, "nt-prelude-local.bytecode", " local")]
        {
            let fresh = engine.compile_prelude(parts).unwrap();
            assert!(
                fresh == held,
                "qjs/{file} ({} bytes) is not the prelude compiled now ({} bytes): write it again with \
                 cargo run -p neoteletext-script --example prelude-bytecode{argument} > native/script/qjs/{file}",
                held.len(),
                fresh.len()
            );
            assert_eq!(&*engine.prelude(parts).unwrap(), held);
        }
    }

    /// Limits audit T-8 (DEC-8338, DEC-8220): the time to evaluate a script
    /// of `MAX_SCRIPT_BYTES` and of larger sizes, and the QuickJS heap it
    /// leaves held, for three shapes of source (many small functions, one
    /// long string literal, one large array of numbers), to say whether
    /// the size binds before the heap (`QUICKJS_HEAP_BYTES`). A script
    /// past `MAX_SCRIPT_BYTES` is given here as `eval` gives one, without
    /// its size check. Printed, not asserted.
    #[test]
    #[ignore = "a measurement, run by hand in a release build: cargo test --release -p neoteletext-script --lib script_size -- --ignored --nocapture"]
    fn script_size_measurement() {
        use core::fmt::Write as _;
        const KIB: usize = 1024;
        fn functions(size: usize) -> String {
            let mut source = String::with_capacity(size + 64);
            let mut index = 0_usize;
            while source.len() < size {
                let _ = writeln!(source, "function f{index}(a) {{ return a * {index} + 1; }}");
                index += 1;
            }
            source
        }
        fn string(size: usize) -> String {
            format!("var s = \"{}\";", "x".repeat(size.saturating_sub(12)))
        }
        fn numbers(size: usize) -> String {
            let mut source = String::from("var a = [");
            let mut index = 0_usize;
            while source.len() < size {
                let _ = write!(source, "{},", index % 100_000);
                index += 1;
            }
            source.push_str("0];");
            source
        }
        type Shape = (&'static str, fn(usize) -> String);
        let shapes: [Shape; 3] = [("functions", functions), ("string", string), ("numbers", numbers)];
        for size in [256 * KIB, 512 * KIB, MAX_SCRIPT_BYTES, 2 * MAX_SCRIPT_BYTES, 4 * MAX_SCRIPT_BYTES, 8 * MAX_SCRIPT_BYTES] {
            for (name, make) in shapes {
                let source = make(size);
                let mut machine = opened();
                let before = machine.heap_bytes();
                let backstop = crate::clock::after(Duration::from_secs(60));
                let deadline: Deadlines = backstop.into();
                let length = i32::try_from(source.len()).unwrap();
                let began = Instant::now();
                let code = machine.enter(&machine.exports.alloc.clone(), length + 1, backstop).unwrap();
                let label = machine.enter(&machine.exports.alloc.clone(), 2, backstop).unwrap();
                let outcome = if code == 0 || label == 0 {
                    "no room in the module".to_owned()
                } else {
                    machine.put(code, source.as_bytes()).unwrap();
                    machine.put(code + length, &[0]).unwrap();
                    machine.put(label, b"m\0").unwrap();
                    let (bits, interrupted) = machine.enter_script(&machine.exports.eval.clone(), (ContextId::Page.number(), code, length, label, 1), deadline);
                    match bits.and_then(|bits| machine.finish(bits, began, interrupted, backstop)) {
                        Ok(entry) => entry.error.map_or_else(|| "ran".to_owned(), |error| format!("threw: {error:.60}")),
                        Err(stop) => format!("stopped: {stop:?}"),
                    }
                };
                let took = began.elapsed();
                println!(
                    "T-8 {name} {} KiB: {:.1} ms, heap {} KiB before, {} KiB after, linear memory {} KiB: {outcome}",
                    source.len() / KIB,
                    took.as_secs_f64() * 1e3,
                    before / KIB,
                    machine.heap_bytes() / KIB,
                    machine.linear_bytes() / KIB
                );
            }
        }
    }
}
