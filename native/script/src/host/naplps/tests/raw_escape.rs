//! `NaplpsPainter.raw(bytes)` at the host (script-api.md section 7.3,
//! "Raw NAPLPS"; REQ-7711, DEC-7713): a backdrop fragment's WAITs count
//! against the generation's wait budget; a fragment may call the
//! context's own symbols and no other context's; and a refused fragment
//! changes nothing. Each test fails on the code before the escape, where
//! the call's number was no call of the painter.

use super::*;

const ESC: u8 = 0x1B;
const SS3: u8 = 0x1D;
/// The macro set into G3 (section 4.3.2, Table 1).
const MACRO_INTO_G3: [u8; 3] = [ESC, 0x2B, 0x7A];

fn raw(bytes: &[u8]) -> Vec<i32> {
    let mut program = vec![Paint::RAW as i32, i32::try_from(bytes.len()).unwrap()];
    program.extend(bytes.iter().map(|byte| i32::from(*byte)));
    program
}

#[test]
fn a_backdrop_fragment_s_waits_count_against_the_wait_budget() {
    let mut host = host();
    // WAIT of 5 tenths, typed; then 5 and 7 tenths, raw.
    let mut program = vec![Paint::WAIT as i32, 5];
    program.extend(raw(&[SO, 0x3D, 0x5C, 0x45, 0x3D, 0x5C, 0x47]));
    assert_eq!(paint(&mut host, Op::NP_PAINT, &program), Reply::Undefined);
    let Reply::Text(budget) = call(&mut host, Op::BUDGET, &[]) else { panic!("the budget is text") };
    // A WAIT is bounded by one PDI's length (MAX_WAIT_TENTHS), not by a
    // budget of the generation; the ticks are reported, with no limit.
    assert!(budget.contains("\"waitTicks\":{\"used\":102,\"limit\":null}"), "{budget}");
}

#[test]
fn a_fragment_calls_the_context_s_own_symbols_only() {
    let mut host = host();
    let own = symbol(&mut host, &RECT);
    let other = match symbol_in(&mut host, CHANNEL, 0, (8, 8), &RECT) {
        Reply::Int(handle) => handle,
        reply => panic!("{reply:?}"),
    };
    assert_ne!(own, other);
    // The page's first symbol is macro 2/0, the channel's first 7/0.
    let mut call_own = MACRO_INTO_G3.to_vec();
    call_own.extend_from_slice(&[SS3, 0x20]);
    assert_eq!(paint(&mut host, Op::NP_PAINT, &raw(&call_own)), Reply::Undefined);
    let before = host.naplps.staged.len();
    let mut call_other = MACRO_INTO_G3.to_vec();
    call_other.extend_from_slice(&[SS3, 0x70]);
    match paint(&mut host, Op::NP_PAINT, &raw(&call_other)) {
        Reply::Type(message) => assert!(message.contains("macro 0x70"), "{message}"),
        reply => panic!("{reply:?}"),
    }
    assert_eq!(host.naplps.staged.len(), before, "a refused fragment stages nothing");
}

#[test]
fn a_refused_fragment_changes_nothing() {
    let mut host = host();
    paint(&mut host, Op::NP_PAINT, &RECT);
    let (staged, painter) = (host.naplps.staged.clone(), format!("{:?}", host.naplps.painter));
    let mut program = RECT.to_vec();
    program.extend(raw(&[SO, RESET, 0x7F, 0x7F]));
    match paint(&mut host, Op::NP_PAINT, &program) {
        Reply::Type(message) => assert!(message.contains("RESET"), "{message}"),
        reply => panic!("{reply:?}"),
    }
    assert_eq!((host.naplps.staged.clone(), format!("{:?}", host.naplps.painter)), (staged, painter));
}
