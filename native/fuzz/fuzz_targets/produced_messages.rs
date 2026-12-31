//! Every message a process of the browser can make is taken back by the
//! process it is sent to (REQ-8058 part 4(b)): from the fuzzer's bytes,
//! a message of each kind on each pipe as its producer can make it,
//! written by the producer's writer and read back, whole and unchanged,
//! by the receiver's reader. A decoder whose own message its writer
//! refused was started again without end (DEC-8053); this finds the next
//! such disagreement before a page does.
#![no_main]

use libfuzzer_sys::fuzz_target;
use protocol::produced::{Pipe, Source, check};

fuzz_target!(|data: &[u8]| {
    // The first two bytes choose the pipe and the kind, so the fuzzer's
    // coverage feedback can steer each kind's fields from the rest.
    let mut source = Source::new(data);
    let pipe = Pipe::ALL[usize::from(source.u8()) % Pipe::ALL.len()];
    let kind = usize::from(source.u8()) % pipe.kinds();
    if let Err(disagreement) = check(pipe, kind, &mut source) {
        panic!("{disagreement}");
    }
});
