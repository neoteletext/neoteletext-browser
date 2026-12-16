//! The animation store's tests: many operations against many drawings
//! leave every state as the engine's own state would be, and an
//! operation costs the same however many drawings hold state (DEC-8009
//! item 1).

#![allow(clippy::arithmetic_side_effects, clippy::unwrap_used, clippy::indexing_slicing, reason = "a test counts what it made")]

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use neoteletext_rules::animate::{AnimationState, Operation, OperationKind};
use neoteletext_rules::table::Target;

use super::Store;

/// A small generator of the same numbers on every run (a linear
/// congruential generator, Knuth's MMIX constants), so that a failure can
/// be run again.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

/// One operation of every kind a step may carry, and the decoder's own
/// `reset`, chosen by `numbers`.
fn any_kind(numbers: &mut Numbers) -> OperationKind {
    let small = |numbers: &mut Numbers| i16::try_from(numbers.below(200)).unwrap() - 100;
    match numbers.below(9) {
        0 => OperationKind::Show,
        1 => OperationKind::Hide,
        2 => OperationKind::Look(u8::try_from(numbers.below(4)).unwrap()),
        3 => OperationKind::Move { relative: numbers.below(2) == 0, x: small(numbers), y: small(numbers) },
        4 => OperationKind::Order { layer: u8::try_from(numbers.below(4)).unwrap(), order: i8::try_from(numbers.below(100)).unwrap() },
        5 => OperationKind::Frame(u16::try_from(numbers.below(16)).unwrap()),
        6 => OperationKind::Cycle {
            first: 0,
            last: u16::try_from(numbers.below(16)).unwrap(),
            period: 1 + u16::try_from(numbers.below(30)).unwrap(),
            once: false,
        },
        7 => OperationKind::StopCycle,
        _ => OperationKind::Reset,
    }
}

/// Every drawing's own position, which a relative move starts from.
fn own(target: Target) -> (i16, i16) {
    let number = i16::try_from(target.number % 1000).unwrap();
    (number, -number)
}

/// DEC-8009 item 1: 200,000 operations of every kind, on 5,000 objects
/// and 5,000 controls of the same numbers, with targets forgotten
/// between, leave each target the state the engine's own
/// `AnimationState` gives it, a reset or a forgetting leaves it none, a
/// control and an object of one number are two targets, and the store
/// lists exactly the targets that hold state.
#[test]
fn many_operations_on_many_drawings_leave_each_its_own_state() {
    const DRAWINGS: u64 = 5_000;
    const OPERATIONS: u32 = 200_000;
    let mut numbers = Numbers(8009);
    let mut store = Store::new();
    let mut expected: BTreeMap<(u8, u16), (Target, AnimationState)> = BTreeMap::new();
    for tick in 0..OPERATIONS {
        let number = 1 + u16::try_from(numbers.below(DRAWINGS)).unwrap();
        let target = if numbers.below(2) == 0 { Target::object(number) } else { Target::control(number) };
        let place = (target.kind.code(), target.number);
        if numbers.below(50) == 0 {
            store.forget(target);
            expected.remove(&place);
            continue;
        }
        let kind = any_kind(&mut numbers);
        store.apply(&Operation { target, kind }, own(target), tick);
        if kind == OperationKind::Reset {
            expected.remove(&place);
        } else {
            expected.entry(place).or_insert((target, AnimationState::default())).1.apply(kind, own(target), tick);
        }
    }
    let mut held: Vec<(u8, u16)> = store.entries().iter().map(|(target, _)| (target.kind.code(), target.number)).collect();
    held.sort_unstable();
    assert_eq!(held, expected.keys().copied().collect::<Vec<_>>(), "the targets that hold state");
    assert!(held.len() > 1_000, "the test keeps many states: {}", held.len());
    for number in 1..=u16::try_from(DRAWINGS).unwrap() {
        for target in [Target::object(number), Target::control(number)] {
            let wanted = expected.get(&(target.kind.code(), number)).map(|(_, state)| state);
            assert_eq!(store.get(target), wanted, "{target:?}");
        }
    }
    let advanced: usize = {
        let mut count = 0;
        store.advance(OPERATIONS + 60, &mut |_| count += 1);
        count
    };
    let cycling = expected.values().filter(|(_, state)| state.cycle.is_some()).count();
    assert!(advanced <= cycling, "only cycles change frame");
    store.clear();
    assert!(store.entries().is_empty() && store.get(Target::object(1)).is_none());
}

/// The least time `operations` operations take on a store whose
/// `drawings` drawings each hold state, over a few runs, each operation
/// on one of the drawings that took state last.
fn least_time(drawings: u16, operations: u16) -> Duration {
    const RUNS: usize = 5;
    let mut store = Store::new();
    for number in 1..=drawings {
        store.apply(&Operation { target: Target::object(number), kind: OperationKind::Show }, (0, 0), 0);
    }
    let mut least = Duration::MAX;
    for _ in 0..RUNS {
        let started = Instant::now();
        for step in 0..operations {
            let number = drawings - step % drawings.min(operations);
            store.apply(&Operation { target: Target::object(number), kind: OperationKind::Move { relative: true, x: 1, y: 0 } }, (0, 0), 1);
        }
        least = least.min(started.elapsed());
    }
    least
}

/// DEC-8009 item 1: an operation on a picture of 16,384 drawings that hold
/// state costs about what one on a picture of 64 does, so that a step's
/// operations, bounded by its bytes alone, cost the decoder the same
/// whatever the picture holds. A search of the states in turn makes the
/// larger picture's operations hundreds of times dearer; the bound of
/// sixteen times leaves room for the larger store's cache misses on a
/// busy machine.
#[test]
fn an_operation_costs_the_same_however_many_drawings_hold_state() {
    const OPERATIONS: u16 = 4_096;
    const FEW: u16 = 64;
    const MANY: u16 = 16_384;
    const MOST_RATIO: u32 = 16;
    let few = least_time(FEW, OPERATIONS);
    let many = least_time(MANY, OPERATIONS);
    println!("{OPERATIONS} operations: {few:?} on {FEW} drawings, {many:?} on {MANY}");
    assert!(many <= few.max(Duration::from_micros(1)) * MOST_RATIO, "{many:?} on {MANY} drawings against {few:?} on {FEW}");
}
