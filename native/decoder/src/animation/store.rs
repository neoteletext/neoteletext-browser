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

use neoteletext_rules::animate::{AnimationState, Operation, OperationKind};
use neoteletext_rules::table::Target;

/// The animation states of one sub-page's drawings or objects, in the
/// order they were first given one.
#[derive(Clone, Debug, Default)]
pub struct Store {
    entries: Vec<(Target, AnimationState)>,
}

impl Store {
    /// A store with no state.
    #[must_use]
    pub const fn new() -> Self {
        Self { entries: Vec::new() }
    }

    /// The targets that hold state, with their states.
    #[must_use]
    pub fn entries(&self) -> &[(Target, AnimationState)] {
        &self.entries
    }

    /// The state of `target`, if it holds one.
    #[must_use]
    pub fn get(&self, target: Target) -> Option<&AnimationState> {
        self.entries.iter().find(|(held, _)| *held == target).map(|(_, state)| state)
    }

    /// Changes the state of `target` in place, if it holds one.
    pub fn get_mut(&mut self, target: Target) -> Option<&mut AnimationState> {
        self.entries.iter_mut().find(|(held, _)| *held == target).map(|(_, state)| state)
    }

    /// Applies one operation at tick `tick`; `own` is the target's own
    /// position. The caller has checked that the renderer holds the
    /// target.
    pub fn apply(&mut self, operation: &Operation, own: (i16, i16), tick: u32) {
        let place = self.entries.iter().position(|(held, _)| *held == operation.target);
        if operation.kind == OperationKind::Reset {
            if let Some(place) = place {
                self.entries.remove(place);
            }
            return;
        }
        let place = place.unwrap_or_else(|| {
            self.entries.push((operation.target, AnimationState::default()));
            self.entries.len().saturating_sub(1)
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

    /// Forgets the state of `target` (ANIM-6: last writer wins).
    pub fn forget(&mut self, target: Target) {
        self.entries.retain(|(held, _)| *held != target);
    }

    /// Forgets every state.
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}
