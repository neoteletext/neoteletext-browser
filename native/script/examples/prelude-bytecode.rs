//! Writes the prelude with every part, compiled now by the script engine's
//! module to QuickJS's bytecode, to standard output: the bytes
//! `qjs/nt-prelude.bytecode` must hold (`machine::PRELUDE_BYTECODE`,
//! TODO-7704 step 1). After a change to the prelude's source, the
//! operations and bounds it is given, or the module:
//!   cargo run -p neoteletext-script --example prelude-bytecode > native/script/qjs/nt-prelude.bytecode

use std::io::Write as _;
use std::process::ExitCode;

use neoteletext_script::Engine;
use neoteletext_script::ops::Parts;

fn main() -> ExitCode {
    let bytecode = match Engine::new().and_then(|engine| engine.compile_prelude(Parts::ALL)) {
        Ok(bytecode) => bytecode,
        Err(stop) => {
            eprintln!("prelude-bytecode: {stop}");
            return ExitCode::FAILURE;
        }
    };
    match std::io::stdout().lock().write_all(&bytecode) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("prelude-bytecode: {error}");
            ExitCode::FAILURE
        }
    }
}
