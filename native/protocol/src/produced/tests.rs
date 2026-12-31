//! The property of REQ-8058 part 4(b), from fixed seeds: every kind of
//! message on every pipe, as its producer can make it, is accepted by its
//! receiver whole and unchanged. The fuzz target `produced_messages`
//! checks the same from a fuzzer's bytes.

use super::{Checked, Pipe, Source, check, kind_made};

/// The seeds each kind is made from.
const SEEDS_PER_KIND: u64 = 128;
/// The bytes a message's fields are drawn from: enough for the longest
/// lists most kinds have, so that a list at its bound is made.
const SOURCE_BYTES: usize = 64 * 1024;

/// A seed's bytes: `SplitMix64` (Steele, Lea and Flood, "Fast splittable
/// pseudorandom number generators", OOPSLA 2014), so that a failure names
/// a seed that makes it again.
fn bytes_of(seed: u64) -> Vec<u8> {
    const GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut state = seed;
    let mut bytes = Vec::with_capacity(SOURCE_BYTES);
    while bytes.len() < SOURCE_BYTES {
        state = state.wrapping_add(GAMMA);
        let mut mixed = state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^= mixed >> 31;
        bytes.extend_from_slice(&mixed.to_be_bytes());
    }
    bytes
}

/// Every kind's maker makes that kind, and every kind compiled in round
/// trips from some seed: a maker that never makes a message its writer
/// takes is a maker that checks nothing.
#[test]
fn every_kind_is_made_and_round_trips() {
    let seeds: Vec<(u64, Vec<u8>)> = (0..SEEDS_PER_KIND).map(|seed| (seed, bytes_of(seed))).collect();
    for pipe in Pipe::ALL {
        for kind in 0..pipe.kinds() {
            let (mut round_tripped, mut compiled_out) = (0_u64, false);
            for (seed, bytes) in &seeds {
                let made = kind_made(pipe, kind, &mut Source::new(bytes));
                assert!(made.is_none_or(|made| made == kind), "{pipe:?}: asked for kind {kind}, made kind {made:?}");
                match check(pipe, kind, &mut Source::new(bytes)) {
                    Ok(Checked::RoundTripped) => round_tripped += 1,
                    Ok(Checked::CompiledOut) => compiled_out = true,
                    Ok(Checked::LongerThanAFrame) => {}
                    Err(disagreement) => panic!("seed {seed}: {disagreement}"),
                }
            }
            assert!(compiled_out || round_tripped > 0, "{pipe:?} kind {kind}: no seed made a message that fits a frame");
        }
    }
}

/// DEC-8053, the case REQ-8058 starts from: a page with no rule table
/// tells the trusted core its scripts' watch list in a `RulesOpen` of
/// generation 0, which asks for no input (RULE-50). The reader as it was
/// at browser commit cf7421c3 refused it as "rules of no table".
#[test]
fn a_page_of_no_table_tells_its_scripts_watch_list() {
    use crate::audio::{CHANNEL_DEVICE, WatchSlot};
    use crate::decoder::FromDecoder;
    use crate::rules::{PageSub, RulesOpen};
    let slot = WatchSlot { channel: 0, device: CHANNEL_DEVICE, kind: neoteletext_rules::table::WATCH_LEVEL, part: 0 };
    let open = FromDecoder::RulesOpen(RulesOpen { page: PageSub::new(0x743, 0), generation: 0, interest: 0, watch: vec![slot], wheel: vec![], keys: vec![] });
    let mut bytes = Vec::new();
    crate::decoder::write_to_core(&mut bytes, &open).unwrap_or_else(|error| panic!("the decoder refuses its own {open:?}: {error}"));
    assert_eq!(crate::decoder::read_from_decoder(&mut bytes.as_slice()).unwrap(), Some(open));
}
