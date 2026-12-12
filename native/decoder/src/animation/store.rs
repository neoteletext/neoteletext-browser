//! A picture sub-page's animation states (ANIM-6), with the cycles its
//! renderer has no clock to run (ANIM-14), for every drawing or object
//! the renderer holds.
//!
//! The engine's `AnimationStore<N>` holds at most `N` states and lets at
//! most a given number cycle; both picture renderers withdrew those
//! counts (the ReGIS renderer's `MAX_ANIMATED_DRAWINGS` and
//! `MAX_CYCLING_OBJECTS`, the NAPLPS renderer's `MAX_ANIMATED_OBJECTS`
//! and `MAX_CYCLING_OBJECTS`; REQ-7743, TODO-7750, TODO-7751). This store
//! has no count of its own: a state is made only for a drawing or object
//! the renderer holds and is forgotten when the renderer drops it, so the
//! states are bounded by the renderer's own byte bound on what it holds
//! (REQ-7743 item 2, one bound per resource). Each state is the engine's
//! [`AnimationState`], changed by its own `apply` and `advance`.
//!
//! **Keyed, so that an operation costs the same however many states are
//! held** (DEC-8009 item 1). A step's animation section is bounded by its
//! bytes alone, not by a count of operations, and the script host that
//! sends it is treated as hostile: were each operation to search the
//! states in turn, a step of many operations against a picture of many
//! drawings would cost their product. The states are kept in a list, in
//! the order they were first given one, with an index from each target
//! to its place; applying, reading and forgetting one is a lookup in the
//! index, and a forgotten state's place is filled by the last, so nothing
//! is shifted. The index is the standard library's `HashMap`, whose keys
//! are hashed with a key chosen at random for each map, so a script host
//! cannot choose targets that collide.

use std::collections::HashMap;

use neoteletext_rules::animate::{AnimationState, Operation, OperationKind};
use neoteletext_rules::table::Target;

/// A target as the index's key: its kind's byte above its number, every
/// target a key of its own (RULE-12: a kind and a 16-bit number).
fn key(target: Target) -> u32 {
    (u32::from(target.kind.code()) << u16::BITS) | u32::from(target.number)
}

/// The animation states of one sub-page's drawings or objects.
#[derive(Clone, Debug, Default)]
pub struct Store {
    /// The targets that hold state, with their states.
    entries: Vec<(Target, AnimationState)>,
    /// Each target's place in `entries`.
    places: HashMap<u32, usize>,
}

impl Store {
    /// A store with no state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The targets that hold state, with their states.
    #[must_use]
    pub fn entries(&self) -> &[(Target, AnimationState)] {
        &self.entries
    }

    /// The state of `target`, if it holds one.
    #[must_use]
    pub fn get(&self, target: Target) -> Option<&AnimationState> {
        let place = *self.places.get(&key(target))?;
        self.entries.get(place).map(|(_, state)| state)
    }

    /// Changes the state of `target` in place, if it holds one.
    pub fn get_mut(&mut self, target: Target) -> Option<&mut AnimationState> {
        let place = *self.places.get(&key(target))?;
        self.entries.get_mut(place).map(|(_, state)| state)
    }

    /// Applies one operation at tick `tick`; `own` is the target's own
    /// position. The caller has checked that the renderer holds the
    /// target.
    pub fn apply(&mut self, operation: &Operation, own: (i16, i16), tick: u32) {
        if operation.kind == OperationKind::Reset {
            self.forget(operation.target);
            return;
        }
        let entries = &mut self.entries;
        let place = *self.places.entry(key(operation.target)).or_insert_with(|| {
            entries.push((operation.target, AnimationState::default()));
            entries.len().saturating_sub(1)
        });
        if let Some((_, state)) = self.entries.get_mut(place) {
            state.apply(operation.kind, own, tick);
        }
    }

    /// Advances every cycle to tick `tick` (RULE-5 step 6), giving each
    /// target whose frame changed to `changed`.
    pub fn advance(&mut self, tick: u32, changed: &mut dyn FnMut(Target)) {
        for (target, state) in &mut self.entries {
            if state.advance(tick) {
                changed(*target);
            }
        }
    }

    /// Forgets the state of `target` (ANIM-6: last writer wins). The last
    /// state takes its place.
    pub fn forget(&mut self, target: Target) {
        let Some(place) = self.places.remove(&key(target)) else { return };
        if place >= self.entries.len() {
            return;
        }
        self.entries.swap_remove(place);
        if let Some((moved, _)) = self.entries.get(place) {
            self.places.insert(key(*moved), place);
        }
    }

    /// Forgets every state.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.places.clear();
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
