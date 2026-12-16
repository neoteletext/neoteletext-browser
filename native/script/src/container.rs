//! One container (script-api.md section 3.1): one instance of the script
//! engine's module holding at most a channel context and a page context,
//! with the event loop that steps them (section 3.2) and the time budget
//! that holds them (the security review's findings S-04 and S-05,
//! TODO-7270 and TODO-7271).
//!
//! A step runs, in order: the input events of the step, each to the page
//! context and then the channel context; network events that arrived;
//! timers that are due; and the tick. Microtasks run to exhaustion after
//! each callback, inside its limit. Three bounds hold the time, all on
//! the scripts' clock (`crate::clock`) from entry to exit, so that time
//! inside a host call is the script's time. Only the first stops
//! anything; the others slow the scripts (REQ-7744, DEC-7745 item 2):
//!
//! - [`INTERRUPT_TIME_LIMIT`] for a page's top level and any one
//!   callback with its microtasks: an entry that runs past it without
//!   returning, an infinite loop, is interrupted inside QuickJS, the
//!   callback abandoned with an error in the page's log, and the context
//!   goes on (REQ-7744 item 3). [`RUNAWAY_TIME_LIMIT`] stands behind it
//!   for every entry, the handling of `close` included: one QuickJS did
//!   not stop by then is trapped and the container stopped for good,
//!   since the module's state after a trap is not trusted;
//! - [`STEP_TIME_BUDGET`] for everything a step runs: once it is used no
//!   further callback of the step starts, and the rest waits for the next
//!   step (lost releases are not held back by it);
//! - [`SECOND_TIME_BUDGET`] over any [`TICKS_PER_SECOND`] consecutive
//!   ticks, the scripts' share of the processor: once their window holds
//!   it they are slowed. No callback, top level or step of theirs starts,
//!   lost releases and the host's own reports included, until their use
//!   over the window is back under it. Input, timers, network events and
//!   reports wait in their order and within their bounds, a tick that
//!   could not start is counted in the next one's `missed`, an opening
//!   waits with its source, and the budget report counts the steps slowed
//!   (`slowedSteps`, section 3.7). A context's top level and the handling
//!   of its `close` run outside any step, and their time joins the window
//!   at the next step's tick, so that opening one page after another
//!   counts as a step's work does (finding P09-3 of the security review of
//!   3 December 2026, TODO-7595 section 2). A step's time is counted from
//!   the tick it ended at, the ticks its own time spans after the tick it
//!   was asked at, so that a long entry stays in the window for a whole
//!   window after it, which is what holds the scripts to their share
//!   whatever the length of an entry up to the runaway bound
//!   ([`RUNAWAY_TIME_LIMIT`]'s derivation).
//!
//! [`CALLBACK_TIME_LIMIT`] is a figure of the budget report only.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use protocol::script::{Batch, ContextId, ContextOpen, Event, FailReason, SoundReport, Step};
use protocol::web::{FromWebClient, ToWebClient};

use crate::host::{Host, percent};
use crate::host::{Input, InputPayload};
use crate::limits::{
    CALLBACK_TIME_LIMIT, INTERRUPT_TIME_LIMIT, MAX_EVENTS_PER_TICK, MAX_KEY_NAME_BYTES, MAX_KEYS_DOWN, MAX_NETWORK_EVENTS_PER_STEP, MAX_POINTER_OBJECTS,
    MAX_QUEUED_EVENTS, MAX_TEXT_EVENT_BYTES, MAX_URL_BYTES, RUNAWAY_TIME_LIMIT, SECOND_TIME_BUDGET, STEP_TIME_BUDGET, TICK_TIME, TICKS_PER_SECOND,
};
use crate::link::{Context as _, DISPATCH_ORDER, LinkError, check_open};
use crate::machine::{Deadlines, Engine, Entry, Given, Machine, Stop};
use crate::ops::{DispatchBit, EventKind, Handle, KeyBit, NavigateCause, Parts, PointerAction};
use crate::random::math_seed;
use crate::watchdog::Watchdog;

/// The log levels the container itself writes at: a warning, an error.
const LEVEL_WARN: u8 = protocol::script::batch::LOG_WARN;
/// What the log says when the scripts' window first holds the second's
/// budget: they are slowed, never stopped (REQ-7744).
const SECOND_BUDGET_SLOWING: &str = "SECOND_TIME_BUDGET: the scripts used their share of a second's time and are slowed: nothing of theirs starts until their use over the second is back under it";
/// What the log says of a context closed while the scripts were slowed.
const CLOSE_NOT_RUN: &str = "SECOND_TIME_BUDGET: the context closed while the scripts were slowed, and its close handler was not run";
const LEVEL_ERROR: u8 = protocol::script::batch::LOG_ERROR;
/// The bits of a pointer event's first whole number that hold the action.
const POINTER_ACTION_MASK: i32 = 0x0F;
/// The whole numbers a pointer event's payload starts with: the pointer's
/// number, its buttons, and its place within the thing hit.
const POINTER_PAYLOAD_INTS: usize = 4;
/// The whole numbers of a wheel event's payload: the pointer's number,
/// its place, and its place within the thing hit (section 4.2: a wheel
/// event carries the pointer event's fields).
const WHEEL_PAYLOAD_INTS: usize = 5;
/// Where a wheel event's payload holds the pointer's place and its place
/// within the thing hit.
const WHEEL_PLACE: core::ops::Range<usize> = 1..3;
const WHEEL_LOCAL: core::ops::Range<usize> = 3..WHEEL_PAYLOAD_INTS;
/// The low 31 bits of a tick count, as a tick event carries it.
const TICK_MASK: u64 = 0x7FFF_FFFF;
/// The name a script is run under when it has no address.
const UNNAMED_SCRIPT: &str = "script.js";
/// The limit [`TimeLimits::unhurried`] gives everything: an hour.
const UNHURRIED: Duration = Duration::from_secs(3600);

/// The time a container's scripts are held to (section 3.2 rule 1 and
/// section 10.6), as one value so that the program that runs the library
/// states its policy in one place. The browser's script host uses the
/// default, which is the named constants and nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeLimits {
    /// A script's top level or callback, after which QuickJS interrupts
    /// it and the context goes on: [`INTERRUPT_TIME_LIMIT`].
    pub interrupt: Duration,
    /// Any one entry, after which it is trapped and the container
    /// stopped: [`RUNAWAY_TIME_LIMIT`].
    pub runaway: Duration,
    /// The figure one callback's time is reported against:
    /// [`CALLBACK_TIME_LIMIT`]. It stops nothing.
    pub callback: Duration,
    /// Everything one step runs: [`STEP_TIME_BUDGET`].
    pub step: Duration,
    /// Script time in any second of ticks, past which the scripts are
    /// slowed: [`SECOND_TIME_BUDGET`].
    pub second: Duration,
}

impl Default for TimeLimits {
    fn default() -> Self {
        Self { interrupt: INTERRUPT_TIME_LIMIT, runaway: RUNAWAY_TIME_LIMIT, callback: CALLBACK_TIME_LIMIT, step: STEP_TIME_BUDGET, second: SECOND_TIME_BUDGET }
    }
}

impl TimeLimits {
    /// Limits so long that no clock decides what a script sees: an hour
    /// for each. For a run that must be the same every time it is made
    /// whatever the machine is doing, which a budget on the wall clock
    /// cannot be: the library's tests of behaviour, and the standalone
    /// runner's stepped runs (section 16, "steps time deterministically").
    /// Never for a script that is not the author's own.
    #[must_use]
    pub const fn unhurried() -> Self {
        Self { interrupt: UNHURRIED, runaway: UNHURRIED, callback: UNHURRIED, step: UNHURRIED, second: UNHURRIED }
    }
}

/// How containers are made.
#[derive(Clone, Default)]
pub struct Settings {
    /// The time the scripts are held to.
    pub time: TimeLimits,
    /// The watchdog thread that stands behind every entry, if any: the
    /// script-host program gives one that ends its process.
    pub watchdog: Option<Watchdog>,
}

/// What running a container has cost, for the measurements and the runner.
#[derive(Debug, Default, Clone)]
pub struct Costs {
    /// Making the container: instantiating the module, starting the C library and QuickJS.
    pub container: Duration,
    /// Opening each context: making its realm, running the prelude and the script's top level.
    pub opens: Vec<Duration>,
    /// The script time of the last step, and of the longest.
    pub last_step: Duration,
    /// See `last_step`.
    pub longest_step: Duration,
    /// The longest any one callback has run.
    pub longest_callback: Duration,
    /// The callbacks run.
    pub callbacks: u64,
    /// The steps in which the scripts were slowed: nothing of theirs
    /// started, because their window held the second's budget.
    pub slowed_steps: u64,
}

/// Which contexts a waiting event is still owed to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owed {
    /// Both, the page context first.
    Both,
    /// The channel context alone: the page context has had it, or it is
    /// about the channel context's own load or stream.
    Channel,
    /// The page context alone: it is about its own load or stream.
    Page,
}

/// An input event waiting for a step with time for it (section 4.7).
#[derive(Debug, Clone)]
struct Waiting {
    event: Input,
    /// The step it came in and its place there, for its verdict.
    origin: Option<(u32, usize)>,
    owed: Owed,
    /// A lost release: delivered first and never held back by a budget.
    lost: bool,
}

/// What a container's scripts have used of their share of the processor:
/// the window over a second of ticks and what was used outside steps since
/// the last. A script host that ends a container when its last context
/// closes gives this to the next one it makes ([`Container::share`],
/// [`Container::carry_share`]), so that closing every context and opening
/// another restores no budget: a channel with page scripts alone does
/// that at every change of page (REQ-7744; finding P09-3).
#[derive(Debug, Clone, Default)]
pub struct Share {
    second: VecDeque<(u64, Duration)>,
    last_tick: Option<u64>,
    unstepped: Duration,
    slowed: bool,
    slowed_steps: u64,
}

impl Share {
    /// Nothing used: a script host's first container.
    #[must_use]
    pub const fn new() -> Self {
        Self { second: VecDeque::new(), last_tick: None, unstepped: Duration::ZERO, slowed: false, slowed_steps: 0 }
    }
}

/// An opening that waits while the scripts are slowed: its top level is
/// run at the first step they are not.
struct Pending {
    open: ContextOpen,
    source: Vec<u8>,
    parts: Parts,
}

/// One container.
pub struct Container {
    /// The engine the container was made by, for the prelude's bytecode.
    engine: Engine,
    machine: Machine,
    time: TimeLimits,
    queue: VecDeque<Waiting>,
    /// The script time each step used, at the tick it ended at: the tick
    /// it was asked at and the ticks its own time spans
    /// ([`ended_at`]). Only what is within a second of ticks of the last
    /// step is kept.
    second: VecDeque<(u64, Duration)>,
    /// The tick of the last step, by which the window is read between
    /// steps.
    last_tick: Option<u64>,
    /// Whether the last step was slowed, so that the log says so once
    /// each time the scripts are slowed.
    slowed: bool,
    /// Openings that wait while the scripts are slowed, in the order they
    /// came: at most one a context.
    pending: VecDeque<Pending>,
    /// The ends of host-run animations taken from the host and not yet
    /// told, in the order they ended: they wait while the scripts are
    /// slowed. At most the animations the host holds.
    ends: VecDeque<(ContextId, i32, bool)>,
    /// A change of visibility the scripts have not been told because they
    /// were slowed: the latest; a change back cancels it.
    visibility_owed: Option<i32>,
    /// The script time the step running has used.
    step_used: Duration,
    /// The tick of the step running; none between steps.
    step_tick: Option<u64>,
    /// The script time used outside a step since the last one: each
    /// context's top level and each handling of `close`, which no step's
    /// own budget holds but the second's window does, at the next step's
    /// tick (finding P09-3).
    unstepped: Duration,
    /// Tick events that could not start, for each context's next one.
    missed: [u32; 2],
    costs: Costs,
}

/// Whether a step may carry an event of `kind`: the rest are the host's
/// own to make.
const fn is_input(kind: EventKind) -> bool {
    matches!(
        kind,
        EventKind::KEY_DOWN
            | EventKind::KEY_UP
            | EventKind::TEXT
            | EventKind::POINTER
            | EventKind::WHEEL
            | EventKind::FOCUS
            | EventKind::BLUR
            | EventKind::NAVIGATE
            | EventKind::PAGE_SHOW
            | EventKind::PAGE_HIDE
            | EventKind::UI
    )
}

/// A step's event as the host gives it to a context: of a kind a step
/// may carry, its bytes read as that kind's payload (a key's name, text
/// and addresses as UTF-8; a pointer's whole numbers, four bytes each,
/// big-endian as every number of the message is), within its bound.
fn input_of(event: &Event) -> Result<Input, LinkError> {
    let kind = EventKind::of(event.kind);
    if !is_input(kind) {
        return Err(LinkError::Refused("event kind: only the host makes it"));
    }
    let wrong = LinkError::Refused("event payload");
    let text = || core::str::from_utf8(&event.payload).map(str::to_owned).map_err(|_| LinkError::Refused("event payload"));
    let payload = match kind {
        EventKind::KEY_DOWN | EventKind::KEY_UP => {
            let name = text()?;
            if name.is_empty() || name.len() > MAX_KEY_NAME_BYTES {
                return Err(wrong);
            }
            InputPayload::Text(name)
        }
        EventKind::TEXT => {
            let typed = text()?;
            if typed.len() > MAX_TEXT_EVENT_BYTES {
                return Err(wrong);
            }
            InputPayload::Text(typed)
        }
        EventKind::NAVIGATE | EventKind::PAGE_SHOW => {
            let address = text()?;
            if address.len() > MAX_URL_BYTES {
                return Err(wrong);
            }
            InputPayload::Text(address)
        }
        EventKind::POINTER => {
            let (words, rest) = event.payload.as_chunks::<4>();
            if !rest.is_empty() || words.len() < POINTER_PAYLOAD_INTS || words.len() > POINTER_PAYLOAD_INTS.saturating_add(MAX_POINTER_OBJECTS) {
                return Err(wrong);
            }
            InputPayload::Ints(words.iter().map(|word| i32::from_be_bytes(*word)).collect())
        }
        EventKind::WHEEL => {
            let (words, rest) = event.payload.as_chunks::<4>();
            if !rest.is_empty() || words.len() != WHEEL_PAYLOAD_INTS {
                return Err(wrong);
            }
            InputPayload::Ints(words.iter().map(|word| i32::from_be_bytes(*word)).collect())
        }
        EventKind::UI if !event.payload.is_empty() => InputPayload::Text(text()?),
        _ if event.payload.is_empty() => InputPayload::None,
        _ => return Err(wrong),
    };
    Ok(Input { kind, ints: event.numbers, payload })
}

/// Whether a script may cancel the default action of this event (section
/// 4.2). The host decides, not the prelude: an event whose default is the
/// viewer leaving, or that the browser's own controls caused, cannot be
/// stopped by any script.
fn cancelable(event: &Input) -> bool {
    let [first, ..] = event.ints;
    match event.kind {
        EventKind::KEY_DOWN | EventKind::UI => true,
        EventKind::POINTER => {
            let action = first & POINTER_ACTION_MASK;
            action == PointerAction::DOWN.number() || action == PointerAction::UP.number()
        }
        EventKind::NAVIGATE => first == NavigateCause::SCRIPT.number() || first == NavigateCause::LINK.number() || first == NavigateCause::KEY.number(),
        _ => false,
    }
}

impl Container {
    /// Makes a container with no context, its local time `zone_minutes`
    /// east of UTC.
    ///
    /// # Errors
    /// When the container cannot be made.
    pub fn new(engine: &Engine, settings: &Settings, zone_minutes: i16) -> Result<Self, Stop> {
        let machine = Machine::new(engine, Host::new(), zone_minutes, settings.watchdog.clone())?;
        let costs = Costs { container: machine.start_time, ..Costs::default() };
        Ok(Self {
            engine: engine.clone(),
            machine,
            time: settings.time,
            queue: VecDeque::new(),
            second: VecDeque::new(),
            last_tick: None,
            slowed: false,
            pending: VecDeque::new(),
            ends: VecDeque::new(),
            visibility_owed: None,
            step_used: Duration::ZERO,
            step_tick: None,
            unstepped: Duration::ZERO,
            missed: [0; 2],
            costs,
        })
    }

    /// What running the container has cost.
    #[must_use]
    pub const fn costs(&self) -> &Costs {
        &self.costs
    }

    /// What the scripts have used of their share, for the next container
    /// the same script host makes.
    #[must_use]
    pub fn share(&self) -> Share {
        Share { second: self.second.clone(), last_tick: self.last_tick, unstepped: self.unstepped, slowed: self.slowed, slowed_steps: self.costs.slowed_steps }
    }

    /// Takes on what the scripts of the script host's last container used
    /// of their share, before any context of this one opens.
    pub fn carry_share(&mut self, share: Share) {
        let Share { second, last_tick, unstepped, slowed, slowed_steps } = share;
        self.second = second;
        self.last_tick = last_tick;
        self.unstepped = self.unstepped.saturating_add(unstepped);
        self.slowed = slowed;
        self.costs.slowed_steps = slowed_steps;
        self.machine.host().figures.slowed_steps = slowed_steps;
    }

    /// Whether `context` is open, or its opening waits for the scripts to
    /// be slowed no more.
    #[must_use]
    pub fn is_open(&self, context: ContextId) -> bool {
        self.machine.host_ref().is_open(context) || self.pending.iter().any(|pending| pending.open.context == context)
    }

    /// Why the container was stopped for good, if it was.
    #[must_use]
    pub const fn stopped(&self) -> Option<&Stop> {
        self.machine.stopped()
    }

    /// The bytes of the container's linear memory and of QuickJS's heap in it.
    #[must_use]
    pub fn memory(&self) -> (usize, usize) {
        (self.machine.linear_bytes(), self.machine.heap_bytes())
    }

    /// The bytes the host holds for the container outside that memory.
    #[must_use]
    pub fn host_bytes(&self) -> usize {
        self.machine.host_ref().state_bytes()
    }

    /// The budget report of `context` (section 3.7), as the JSON text
    /// `nt.budget()` is given: for the standalone runner's report
    /// (section 16).
    #[must_use]
    pub fn budget(&self, context: ContextId) -> String {
        self.machine.host_ref().budget(context)
    }

    /// The error a stopped container answers every call with.
    fn stopped_error(&self) -> Option<LinkError> {
        self.machine.stopped().map(|stop| LinkError::Stopped(stop.reason(), stop.to_string()))
    }

    /// Notes that the container has stopped: every context is marked, and
    /// the log says why, under the context whose code was running when it
    /// stopped, so that a channel's author looks in the right file; a
    /// stop that is no one context's doing names none.
    fn note_stop(&mut self, stop: &Stop, running: Option<ContextId>) {
        self.machine.stop(stop.clone());
        let host = self.machine.host();
        host.end_callback();
        host.stop_all(stop.reason());
        host.log_line(LEVEL_ERROR, running, &stop.to_string());
    }

    /// Opens a context and runs `source`'s top level in it, interrupted
    /// by QuickJS past [`INTERRUPT_TIME_LIMIT`] (the context stays open,
    /// as after a throw) and the container stopped past
    /// [`RUNAWAY_TIME_LIMIT`] (REQ-7744 item 3). A top level that throws is logged
    /// and counted as a failure of the context, which stays open with
    /// whatever it had set up, as on the web. While the scripts are slowed
    /// the opening waits, with its source, and its top level runs at the
    /// first step they are not (REQ-7744 item 4).
    ///
    /// # Errors
    /// When a field is past its bound, the context is already open, or
    /// the container is or becomes stopped.
    pub fn open(&mut self, open: ContextOpen, source: &[u8]) -> Result<(), LinkError> {
        // Every part, the network's only for a context with the network
        // (script-api.md section 9.1, DEC-7863): it is about half of what
        // running the prelude costs (TODO-7704 step 2). Leaving out the
        // parts of the other renderers would save under 3 ms and cost a
        // second prelude for each choice (rdm TODO-7386).
        let parts = Parts::for_context(open.flags.network);
        self.open_with_parts(open, source, parts)
    }

    /// As [`Self::open`], with the parts of the prelude named and not
    /// chosen from the opening: for the measurements of what each part
    /// costs a context's start (`tests/start.rs`).
    ///
    /// # Errors
    /// As [`Self::open`].
    pub fn open_with_parts(&mut self, open: ContextOpen, source: &[u8], parts: Parts) -> Result<(), LinkError> {
        check_open(&open, source)?;
        if let Some(error) = self.stopped_error() {
            return Err(error);
        }
        if self.is_open(open.context) {
            return Err(LinkError::Context("is already open"));
        }
        if self.slowed_between_steps() {
            self.pending.push_back(Pending { open, source: source.to_vec(), parts });
            return Ok(());
        }
        self.run_open(open, source, parts)
    }

    /// Runs an opening's prelude and top level.
    fn run_open(&mut self, open: ContextOpen, source: &[u8], parts: Parts) -> Result<(), LinkError> {
        let context = open.context;
        // The prelude's bytecode is the engine's, made once and before
        // the script's start is timed: compiling the browser's own source
        // is no work of the script's.
        let prelude = match self.engine.prelude(parts) {
            Ok(prelude) => prelude,
            Err(stop) => {
                self.note_stop(&stop, Some(context));
                return Err(LinkError::Stopped(stop.reason(), stop.to_string()));
            }
        };
        // The opening's wall-clock time is its cost, for the measurements;
        // its limit is counted on the scripts' clock.
        let began = Instant::now();
        // One pair of deadlines for the whole opening: the page's top level
        // is interrupted at the interrupt bound counted from here; the
        // prelude, the browser's own code, never is.
        let deadlines = Deadlines::after(self.time.interrupt, self.time.runaway);
        let deadline = deadlines.backstop;
        let name = if open.script_url.is_empty() { UNNAMED_SCRIPT.to_owned() } else { open.script_url.clone() };
        let seed = math_seed(&open.seed);
        let result = (|| {
            // The container's first context starts from the snapshot, its
            // prelude already run, when it has every part or every part
            // but the network's (TODO-7704 step 3); any other runs the
            // prelude's bytecode.
            let adopted = (parts == Parts::ALL || parts == Parts::LOCAL) && self.machine.has_spare();
            if adopted {
                self.machine.adopt_context(context, seed, deadline)?;
                // The snapshot holds every part: a context without the
                // network has the network's globals taken off before any
                // of its page's code runs, as if its prelude never made
                // them (DEC-7863).
                if parts == Parts::LOCAL {
                    self.machine.delete_globals(context, &crate::web::NETWORK_GLOBALS, deadline)?;
                }
            } else {
                self.machine.drop_spare(deadline)?;
                self.machine.open_context(context, seed, deadline)?;
            }
            self.machine.host().open(open, source.len());
            self.machine.host().begin_callback(context, None, 0);
            if !adopted {
                let ran = self.machine.run(context, &prelude, deadline)?;
                if ran.threw {
                    return Err(Stop::Container(format!("the prelude failed: {}", ran.error.unwrap_or_default())));
                }
            }
            self.machine.eval(context, source, &name, true, deadlines)
        })();
        self.machine.host().end_callback();
        self.costs.opens.push(began.elapsed());
        match result {
            Ok(entry) => {
                self.after_entry(context, &entry);
                self.unstep(&entry);
                Ok(())
            }
            Err(stop) => {
                self.note_stop(&stop, Some(context));
                Err(LinkError::Stopped(stop.reason(), stop.to_string()))
            }
        }
    }

    /// Ends a context: one handling of `close`, interrupted only past
    /// [`RUNAWAY_TIME_LIMIT`], then every handle, listener and timer of it
    /// is dropped, its sound released and its realm freed. What the
    /// handling staged leaves in the next batch, or by [`Self::drain`]. An
    /// opening still waiting is dropped with its source: its script never
    /// ran. While the scripts are slowed the handling of `close` is not
    /// run, and the log says so: a close cannot wait, and running it then
    /// would let a channel that opens and closes pages use more than its
    /// share (REQ-7744).
    pub fn close(&mut self, context: ContextId) {
        if let Some(index) = self.pending.iter().position(|pending| pending.open.context == context) {
            self.pending.remove(index);
            return;
        }
        if !self.is_open(context) {
            return;
        }
        self.ends.retain(|(owner, _, _)| *owner != context);
        if self.slowed_between_steps() {
            self.machine.host().log_line(LEVEL_WARN, Some(context), CLOSE_NOT_RUN);
        } else if self.machine.stopped().is_none() {
            // Not a step's callback: its time counts in the second's
            // window, not the step's budget.
            if let Ok(Some(entry)) = self.deliver(context, EventKind::CLOSE, [0; 4], Given::None) {
                self.unstep(&entry);
            }
        }
        if self.machine.stopped().is_none()
            && let Err(stop) = self.machine.close_context(context, crate::clock::after(self.time.runaway))
        {
            self.note_stop(&stop, Some(context));
        }
        self.machine.host().close(context);
        self.queue.retain(|waiting| !matches!((context, waiting.owed), (ContextId::Channel, Owed::Channel) | (ContextId::Page, Owed::Page)));
        if let Some(missed) = self.missed.get_mut(context.index()) {
            *missed = 0;
        }
    }

    /// The staged output outside a step: what a `close` handling left.
    pub fn drain(&mut self, sequence: u32) -> Batch {
        self.machine.host().take_batch(sequence, &[])
    }

    /// An answer for a script from the web client, for the next step.
    /// The host checks it and holds it within the network's bounds
    /// (`host::web::Web::arrive`).
    pub fn network(&mut self, event: FromWebClient) {
        self.machine.host().web().arrive(event);
    }

    /// What the scripts asked of the network since the last call.
    pub fn take_requests(&mut self) -> Vec<ToWebClient> {
        self.machine.host().web().take_requests()
    }

    /// Moves an entry run outside any step, which [`Self::after_entry`]
    /// added to the step's time, to the time owed the second's window: a
    /// step sets its own time to zero when it begins, which before this
    /// dropped every opening's and close's time uncounted (finding P09-3).
    fn unstep(&mut self, entry: &Entry) {
        self.step_used = self.step_used.saturating_sub(entry.elapsed);
        self.unstepped = self.unstepped.saturating_add(entry.elapsed);
    }

    /// Whether the step has time left for another callback to start: its
    /// own budget is not used and the scripts are not slowed.
    fn has_time(&self) -> bool {
        self.step_used < self.time.step && !self.window_spent()
    }

    /// Whether the scripts' window holds the second's budget during a
    /// step, so that nothing of theirs may start: they are slowed.
    fn window_spent(&self) -> bool {
        self.second_left().is_some_and(|left| left.is_zero())
    }

    /// Whether the scripts are slowed between steps, read at the last
    /// step's tick with what they used outside steps since.
    fn slowed_between_steps(&self) -> bool {
        self.last_tick.is_some_and(|tick| self.window_at(tick).saturating_add(self.unstepped) >= self.time.second)
    }

    /// The script time the window holds at `tick`: every step counted at a
    /// tick less than a second of ticks before it, or after it (a step
    /// that ended after the tick a later step was asked at).
    fn window_at(&self, tick: u64) -> Duration {
        self.second.iter().filter(|(at, _)| at.saturating_add(TICKS_PER_SECOND) > tick).fold(Duration::ZERO, |sum, (_, used)| sum.saturating_add(*used))
    }

    /// Accounts for an entry that returned: its time, its failure or
    /// success, and its error in the log.
    fn after_entry(&mut self, context: ContextId, entry: &Entry) {
        self.step_used = self.step_used.saturating_add(entry.elapsed);
        self.costs.callbacks = self.costs.callbacks.saturating_add(1);
        self.costs.longest_callback = self.costs.longest_callback.max(entry.elapsed);
        let callback_limit = self.time.callback;
        let host = self.machine.host();
        host.figures.callback_percent = percent(entry.elapsed, callback_limit);
        host.figures.callback_percent_max = host.figures.callback_percent_max.max(host.figures.callback_percent);
        let failed = entry.threw || entry.rejected || entry.dispatch & DispatchBit::THREW.number() != 0;
        if let Some(error) = &entry.error {
            if entry.interrupted {
                host.log_line(LEVEL_ERROR, Some(context), error);
            } else {
                let what = if entry.threw { "uncaught" } else { "unhandled rejection" };
                host.log_line(LEVEL_ERROR, Some(context), &format!("{what}: {error}"));
            }
        }
        if host.count_failure(context, failed) {
            host.release_sound(context);
            host.log_line(LEVEL_ERROR, Some(context), "MAX_CONSECUTIVE_FAILURES: the context failed too many times in a row and was stopped");
        }
    }

    /// Gives `context` one event as a callback, interrupted by QuickJS and
    /// abandoned past the interrupt bound, the container stopped only past
    /// the runaway bound, unless the context is not running or has no
    /// listener for the kind (a timer always has one). The entry, or none
    /// when the context was not entered.
    ///
    /// # Errors
    /// The stop, when the container is or becomes stopped.
    fn deliver(&mut self, context: ContextId, kind: EventKind, numbers: [i32; 4], payload: Given<'_>) -> Result<Option<Entry>, Stop> {
        if let Some(stop) = self.machine.stopped() {
            return Err(stop.clone());
        }
        let host = self.machine.host_ref();
        // A timer always has its callback, and so have the network's,
        // a load's and a stream's events: the prelude's own object for the
        // request, load or stream they answer; and so has an animation's
        // end: the prelude's own `finished` it resolves (section 3.9). A
        // context's components hear keys, text and the pointer whether or
        // not the script listens for them (section 8).
        let answers_own = matches!(
            kind,
            EventKind::TIMER
                | EventKind::SOUND_LOADED
                | EventKind::STREAM_STATE
                | EventKind::STREAM_PEAKS
                | EventKind::SOUND_REFUSED
                | EventKind::ANIMATION_END
        ) || kind.is_network();
        if !host.runs(context) || (!answers_own && !host.listens(context, kind) && !host.ui_hears(context, kind)) {
            return Ok(None);
        }
        // An entry's deadlines are the interrupt bound and, behind it, the
        // runaway bound alone (REQ-7744): what is left of the second's
        // budget no longer cuts them, as it did (DEC-7699 item 6), since
        // passing the budget slows the scripts and the runaway bound's
        // derivation holds them to their share with an entry of any length
        // up to it.
        self.machine.host().begin_callback(context, Some(kind), numbers[0]);
        let began = crate::clock::now();
        let result = self.machine.event(context, kind.number(), numbers, payload, Deadlines::after(self.time.interrupt, self.time.runaway));
        self.machine.host().end_callback();
        if result.is_err() {
            // A callback that was stopped used its time as one that
            // returned does: the step's, the second's and the longest's.
            let ran = crate::clock::since(began);
            self.step_used = self.step_used.saturating_add(ran);
            self.costs.longest_callback = self.costs.longest_callback.max(ran);
        }
        match result {
            Ok(entry) => {
                self.after_entry(context, &entry);
                Ok(Some(entry))
            }
            Err(stop) => {
                self.note_stop(&stop, Some(context));
                Err(stop)
            }
        }
    }

    /// What is left of the second's budget during a step: the budget less
    /// the time the window's earlier steps, this step and the time outside
    /// steps since the last one have used. None between steps.
    fn second_left(&self) -> Option<Duration> {
        let tick = self.step_tick?;
        Some(self.time.second.saturating_sub(self.window_at(tick).saturating_add(self.step_used).saturating_add(self.unstepped)))
    }

    /// Tells the other context of each change of the shared store, while
    /// the step has time (section 3.6: in the same step, after the
    /// callback that made the change).
    fn tell_shared(&mut self) -> Result<(), Stop> {
        while self.has_time() {
            let Some((context, key)) = self.machine.host().take_shared_notice() else { break };
            self.deliver(context, EventKind::SHARED, [0; 4], Given::Text(&key))?;
        }
        Ok(())
    }

    /// Adds an input event to those waiting, by the rules of section 4.7.
    fn enqueue(&mut self, event: Input, origin: Option<(u32, usize)>) {
        let [first, second, third, fourth] = event.ints;
        let is_move = |event: &Input| event.kind == EventKind::POINTER && event.ints[0] & POINTER_ACTION_MASK == PointerAction::MOVE.number();
        if is_move(&event) {
            // Waiting moves for one target become the latest.
            if let Some(waiting) =
                self.queue.iter_mut().find(|waiting| waiting.owed == Owed::Both && is_move(&waiting.event) && waiting.event.ints[3] == fourth)
            {
                waiting.event = event;
                waiting.origin = origin;
                return;
            }
        } else if event.kind == EventKind::WHEEL {
            // Wheel amounts are summed.
            if let Some(waiting) =
                self.queue.iter_mut().find(|waiting| waiting.owed == Owed::Both && waiting.event.kind == EventKind::WHEEL && waiting.event.ints[2] == third)
            {
                waiting.event.ints[0] = waiting.event.ints[0].saturating_add(first);
                waiting.event.ints[1] = waiting.event.ints[1].saturating_add(second);
                // The sum is told where the pointer is now.
                waiting.event.payload = event.payload;
                waiting.origin = origin;
                return;
            }
        }
        if self.queue.len() >= MAX_QUEUED_EVENTS {
            // The oldest moves go first.
            if let Some(index) = self.queue.iter().position(|waiting| is_move(&waiting.event)) {
                self.queue.remove(index);
            } else if is_move(&event) || event.kind == EventKind::WHEEL {
                return;
            } else {
                // A key or button event is lost: the script is given lost
                // releases for everything down, so that nothing stays held.
                self.lose_everything_down();
                return;
            }
        }
        // A release the decoder says was lost (the page lost the keyboard,
        // was paused or is closing) goes ahead of everything but the lost
        // releases already waiting, and is never held back by a budget.
        if event.kind == EventKind::KEY_UP && first & KeyBit::REPEAT_OR_LOST.number() != 0 {
            let after = self.queue.iter().take_while(|waiting| waiting.lost).count();
            self.queue.insert(after, Waiting { event, origin, owed: Owed::Both, lost: true });
            return;
        }
        self.queue.push_back(Waiting { event, origin, owed: Owed::Both, lost: false });
    }

    /// Queues a lost release for every key down and a cancel for the
    /// pointer, ahead of everything waiting; they are never held back.
    fn lose_everything_down(&mut self) {
        let keys = self.machine.host_ref().keys_held();
        for name in keys.into_iter().take(MAX_KEYS_DOWN.saturating_mul(2)) {
            if self.queue.iter().any(|waiting| waiting.lost && waiting.event.payload == InputPayload::Text(name.clone())) {
                continue;
            }
            let event = Input { kind: EventKind::KEY_UP, ints: [KeyBit::REPEAT_OR_LOST.number(), 0, 0, 0], payload: InputPayload::Text(name) };
            self.queue.push_front(Waiting { event, origin: None, owed: Owed::Both, lost: true });
        }
        if self.machine.host_ref().pointer_pressed() && !self.queue.iter().any(|waiting| waiting.lost && waiting.event.kind == EventKind::POINTER) {
            let event =
                Input { kind: EventKind::POINTER, ints: [PointerAction::CANCEL.number(), 0, 0, 0], payload: InputPayload::Ints(vec![0; POINTER_PAYLOAD_INTS]) };
            self.queue.push_front(Waiting { event, origin: None, owed: Owed::Both, lost: true });
        }
    }

    /// Dispatches one waiting event: to the page context, then the channel
    /// context, which is given the same fields with no target (section
    /// 4.5). Its verdict's bits; and whether the channel context is still
    /// owed it because the step ran out of time between the two.
    fn dispatch(&mut self, waiting: &Waiting) -> Result<(i32, bool), Stop> {
        let mut bits = 0;
        let event = &waiting.event;
        // Reports about a thing go to the context that listens to it, and
        // sound's to whoever listens to `nt.sound`.
        let about_thing = matches!(event.kind, EventKind::PAINTED | EventKind::CYCLE_END | EventKind::UI);
        for context in DISPATCH_ORDER {
            if (waiting.owed == Owed::Channel && context == ContextId::Page) || (waiting.owed == Owed::Page && context == ContextId::Channel) {
                continue;
            }
            if context == ContextId::Channel
                && waiting.owed == Owed::Both
                && ((!waiting.lost && !self.has_time()) || self.window_spent())
                && self.machine.host_ref().runs(ContextId::Channel)
            {
                return Ok((bits, true));
            }
            if !self.machine.host_ref().runs(context) {
                continue;
            }
            if about_thing && !self.machine.host_ref().listens_to(context, event.ints[0], event.kind) {
                continue;
            }
            if !self.machine.host().take_in(context, event) {
                continue;
            }
            let mut numbers = event.ints;
            // A key and typed text are heard by the focused component
            // first (section 8): the context is told which that is.
            if matches!(event.kind, EventKind::KEY_DOWN | EventKind::TEXT) {
                numbers[1] = self.machine.host_ref().ui_focused(context);
            }
            let mut ints_given: Vec<i32> = Vec::new();
            let payload = match &event.payload {
                InputPayload::None => Given::None,
                InputPayload::Text(text) => Given::Text(text),
                InputPayload::Bytes(bytes) => Given::Bytes(bytes),
                InputPayload::Ints(ints) => {
                    ints_given.extend(ints);
                    Given::Ints(&[])
                }
            };
            if context == ContextId::Channel {
                // A thing is the page context's: the channel context is
                // told where and what, never which thing.
                match event.kind {
                    EventKind::POINTER => {
                        numbers[3] = Handle::NT.number();
                        ints_given.truncate(POINTER_PAYLOAD_INTS);
                        if let Some(local) = ints_given.get_mut(2..POINTER_PAYLOAD_INTS) {
                            local.copy_from_slice(&[numbers[1], numbers[2]]);
                        }
                    }
                    EventKind::WHEEL => {
                        numbers[2] = Handle::NT.number();
                        if let (Some(place), Some(local)) = (ints_given.get(WHEEL_PLACE).map(<[i32]>::to_vec), ints_given.get_mut(WHEEL_LOCAL)) {
                            local.copy_from_slice(&place);
                        }
                    }
                    _ => {}
                }
            }
            let payload = if matches!(event.payload, InputPayload::Ints(_)) { Given::Ints(&ints_given) } else { payload };
            if let Some(entry) = self.deliver(context, event.kind, numbers, payload)? {
                bits |= entry.dispatch & (DispatchBit::CANCELLED.number() | DispatchBit::HANDLED.number());
            }
            self.tell_shared()?;
        }
        if !cancelable(event) {
            bits &= !DispatchBit::CANCELLED.number();
        }
        Ok((bits, false))
    }

    /// The step's first phase: the input events (section 3.2 item 1).
    fn run_input(&mut self, step: &Step, events: Vec<Input>, verdicts: &mut [u8]) -> Result<(), Stop> {
        // Waiting key repeats are dropped: one an earlier step had no time
        // for is not worth more than the repeat that follows it.
        self.queue.retain(|waiting| !(waiting.event.kind == EventKind::KEY_DOWN && waiting.event.ints[0] & KeyBit::REPEAT_OR_LOST.number() != 0));
        for (index, event) in events.into_iter().enumerate() {
            self.enqueue(event, Some((step.sequence, index)));
        }
        // A load's sounds become its context's to play before its event
        // is heard (version 2). A load's and a stream's events answer the
        // prelude's own objects, and go to the context that holds them
        // alone, as the network's do.
        for values in &step.audio_values {
            self.machine.host().audio_values(values.context, &values.values);
        }
        if let Some(share) = step.render_share {
            self.machine.host().render_share(share);
        }
        let mut owners = Vec::with_capacity(step.sound.len());
        for report in &step.sound {
            let owner = self.machine.host().sound_reported(report);
            owners.push(match (report, owner) {
                (SoundReport::Cue { .. } | SoundReport::Ended { .. }, _) | (SoundReport::Refused { .. }, None) => Some(Owed::Both),
                (_, Some(ContextId::Page)) => Some(Owed::Page),
                (_, Some(ContextId::Channel)) => Some(Owed::Channel),
                (_, None) => None,
            });
        }
        // What the decoder reports of things and of sound joins the queue
        // behind the input, as events the host makes.
        let reports = step
            .painted
            .iter()
            .map(|handle| (EventKind::PAINTED, [*handle, 0, 0, 0], InputPayload::None, Some(Owed::Both)))
            .chain(step.cycle_ended.iter().map(|handle| (EventKind::CYCLE_END, [*handle, 0, 0, 0], InputPayload::None, Some(Owed::Both))))
            .chain(step.sound.iter().zip(owners).map(|(report, owed)| {
                let (kind, ints, payload) = match report {
                    SoundReport::Cue { voice, cue } => (EventKind::SOUND_CUE, [i32::from(*voice), *cue, 0, 0], InputPayload::None),
                    SoundReport::Ended { voice } => (EventKind::SOUND_ENDED, [i32::from(*voice), 0, 0, 0], InputPayload::None),
                    SoundReport::Refused { channel, local, what } => {
                        (EventKind::SOUND_REFUSED, [i32::from(*channel), i32::from(*local), i32::from(what.code()), 0], InputPayload::None)
                    }
                    SoundReport::Loaded { load, outcome } => loaded_event(*load, outcome),
                    SoundReport::Stream(state) => stream_event(state),
                    // Event 26: the stream, the first span, the span's
                    // milliseconds; the peaks (DEC-8300 item 7).
                    SoundReport::StreamPeaks(peaks) => (
                        EventKind::STREAM_PEAKS,
                        [i32::from(peaks.stream), i32::try_from(peaks.first).unwrap_or(i32::MAX), i32::try_from(peaks.span_ms).unwrap_or(i32::MAX), 0],
                        InputPayload::Bytes(peaks.peaks.clone()),
                    ),
                };
                (kind, ints, payload, owed)
            }))
            .chain(step.faults.iter().map(|fault| (EventKind::FAULT, [fault.code, 0, 0, 0], InputPayload::Text(fault.bound.clone()), Some(Owed::Both))));
        for (kind, ints, payload, owed) in reports {
            if let Some(owed) = owed
                && self.queue.len() < MAX_QUEUED_EVENTS
            {
                self.queue.push_back(Waiting { event: Input { kind, ints, payload }, origin: None, owed, lost: false });
            }
        }
        let mut handled = 0_usize;
        while let Some(waiting) = self.queue.front() {
            // Lost releases are delivered first and never held back by the
            // step's budget; while the scripts are slowed they wait too, at
            // the queue's front.
            if self.window_spent() || (!waiting.lost && (!self.has_time() || handled >= MAX_EVENTS_PER_TICK)) {
                break;
            }
            let Some(waiting) = self.queue.pop_front() else { break };
            handled = handled.saturating_add(1);
            let (bits, channel_owed) = self.dispatch(&waiting)?;
            if let Some((sequence, index)) = waiting.origin
                && sequence == step.sequence
                && let Some(verdict) = verdicts.get_mut(index)
            {
                *verdict |= u8::try_from(bits).unwrap_or(0);
            }
            if channel_owed {
                self.queue.push_front(Waiting { owed: Owed::Channel, ..waiting });
                break;
            }
        }
        Ok(())
    }

    /// The second phase: network events that arrived (item 2), at most
    /// [`MAX_NETWORK_EVENTS_PER_STEP`], each to the context whose request
    /// it answers. What the step has no time for waits, in its order.
    fn run_network(&mut self) -> Result<(), Stop> {
        for _ in 0..MAX_NETWORK_EVENTS_PER_STEP {
            if !self.has_time() {
                break;
            }
            let Some(event) = self.machine.host().next_network_event() else { break };
            let payload = match &event.payload {
                InputPayload::None => Given::None,
                InputPayload::Text(text) => Given::Text(text),
                InputPayload::Bytes(bytes) => Given::Bytes(bytes),
                InputPayload::Ints(ints) => Given::Ints(ints),
            };
            self.deliver(event.context, event.kind, event.ints, payload)?;
            self.tell_shared()?;
        }
        Ok(())
    }

    /// The third phase: timers that are due, in order of due tick and then
    /// of creation (item 3). A timer that cannot start stays due.
    fn run_timers(&mut self) -> Result<(), Stop> {
        for context in DISPATCH_ORDER {
            if !self.machine.host_ref().runs(context) {
                continue;
            }
            for id in self.machine.host().due_timers(context) {
                if !self.has_time() {
                    return Ok(());
                }
                // A callback before this one may have cancelled it.
                if !self.machine.host().fire_timer(context, id) {
                    continue;
                }
                self.deliver(context, EventKind::TIMER, [id, 0, 0, 0], Given::None)?;
                self.tell_shared()?;
            }
        }
        Ok(())
    }

    /// The fourth phase: the tick event, for a context whose manifest
    /// asked for this tick (item 4). One that cannot start is counted in
    /// the next one's `missed`.
    fn run_tick(&mut self, step: &Step) -> Result<(), Stop> {
        for context in DISPATCH_ORDER {
            let host = self.machine.host_ref();
            let divisor = u64::from(host.tick_divisor(context));
            let now = host.now(context);
            if divisor == 0 || !host.runs(context) || now.checked_rem(divisor) != Some(0) {
                continue;
            }
            let Some(owed) = self.missed.get(context.index()).copied() else { continue };
            if !self.has_time() {
                if let Some(missed) = self.missed.get_mut(context.index()) {
                    *missed = owed.saturating_add(1);
                }
                continue;
            }
            let missed = owed.saturating_add(u32::from(step.missed).checked_div(u32::try_from(divisor).unwrap_or(1)).unwrap_or(0));
            if let Some(slot) = self.missed.get_mut(context.index()) {
                *slot = 0;
            }
            let tick = i32::try_from(now & TICK_MASK).unwrap_or(0);
            self.deliver(context, EventKind::TICK, [tick, i32::try_from(missed).unwrap_or(i32::MAX), 0, 0], Given::None)?;
            self.tell_shared()?;
        }
        Ok(())
    }

    /// Tells both contexts of a change of visibility, `hidden` 1 or 0;
    /// while the scripts are slowed it is owed instead, and a change back
    /// before they are told cancels it.
    fn tell_visibility(&mut self, hidden: i32) -> Result<(), Stop> {
        if self.window_spent() {
            self.visibility_owed = if self.visibility_owed.is_some() { None } else { Some(hidden) };
            return Ok(());
        }
        for context in DISPATCH_ORDER {
            self.deliver(context, EventKind::VISIBILITY, [hidden, 0, 0, 0], Given::None)?;
        }
        Ok(())
    }

    /// Runs the openings that waited while the scripts were slowed, in
    /// their order, while they are not. A stop is noted where it happens.
    fn run_pending(&mut self) {
        while !self.window_spent() && self.machine.stopped().is_none() {
            let Some(Pending { open, source, parts }) = self.pending.pop_front() else { break };
            let _ = self.run_open(open, &source, parts);
        }
    }

    fn run_phases(&mut self, step: &Step, events: Vec<Input>, verdicts: &mut [u8]) -> Result<(), Stop> {
        if let Some(hidden) = self.visibility_owed.filter(|_| !self.window_spent()) {
            self.visibility_owed = None;
            self.tell_visibility(hidden)?;
        }
        if step.flags.resumed {
            self.machine.host().set_hidden(false);
            self.tell_visibility(0)?;
        }
        self.run_pending();
        // A ReGIS commit the last step's end refused is told first, so
        // that a script hears of it before it draws again (section 6.2).
        // While the scripts are slowed it stays with the host.
        for context in DISPATCH_ORDER {
            if self.window_spent() {
                break;
            }
            if let Some(message) = self.machine.host().regis_take_failure(context) {
                self.deliver(context, EventKind::RG_COMMIT_FAILED, [0; 4], Given::Text(&message))?;
            }
        }
        // The host-run animations that ended at the last step's end, each
        // told to the context that started it, in the order they ended,
        // before it runs again (section 3.9: `finished` resolves). While
        // the scripts are slowed they wait, in their order.
        for context in DISPATCH_ORDER {
            for (id, completed) in self.machine.host().take_animation_ends(context) {
                self.ends.push_back((context, id, completed));
            }
        }
        while !self.window_spent() {
            let Some((context, id, completed)) = self.ends.pop_front() else { break };
            self.deliver(context, EventKind::ANIMATION_END, [id, i32::from(completed), 0, 0], Given::None)?;
        }
        self.run_input(step, events, verdicts)?;
        self.run_network()?;
        self.run_timers()?;
        if step.flags.tick {
            self.run_tick(step)?;
        }
        if step.flags.pausing {
            // Told before the pause. A hidden tab keeps sounding (DEC-7746
            // item 2, TODO-7757 step 2): its held note offs are sent now so
            // that none hangs while its scripts are paused (TODO-7759).
            self.machine.host().set_hidden(true);
            self.tell_visibility(1)?;
            self.machine.host().sound_pausing();
        }
        Ok(())
    }

    /// Runs one step and gives everything it changed as its batch. A
    /// container stopped during the step still answers it, with every
    /// verdict as it then stood (a default not cancelled happens, section
    /// 4.1) and the stop in its state and log; the next call is refused.
    ///
    /// # Errors
    /// When a field is past its bound, or the container was stopped
    /// before this step.
    pub fn step(&mut self, step: &Step) -> Result<Batch, LinkError> {
        step.check().map_err(|error| LinkError::of(&error))?;
        let events = step.events.iter().map(input_of).collect::<Result<Vec<Input>, LinkError>>()?;
        if let Some(error) = self.stopped_error() {
            return Err(error);
        }
        self.step_used = Duration::ZERO;
        self.step_tick = Some(step.tick);
        self.last_tick = Some(step.tick);
        self.machine.host().begin_step(step.tick);
        self.machine.host().regis_reports(step);
        // Slowed: the window holds the second's budget, so nothing of the
        // scripts' starts in this step (REQ-7744 item 1). What the step
        // brings waits in the queue, and its tick is counted as missed.
        let slowed = self.window_spent();
        if slowed {
            self.costs.slowed_steps = self.costs.slowed_steps.saturating_add(1);
            self.machine.host().figures.slowed_steps = self.costs.slowed_steps;
            if !self.slowed {
                self.machine.host().log_line(LEVEL_WARN, None, SECOND_BUDGET_SLOWING);
            }
        }
        self.slowed = slowed;
        let mut verdicts = vec![0_u8; step.events.len()];
        // A stop is noted where it happens; the step is answered either way.
        let _ = self.run_phases(step, events, &mut verdicts);
        self.step_tick = None;
        // The step's one ReGIS commit is checked by the renderer's
        // validator here, inside the step's time: host time is the
        // script's time (section 3.2).
        let began = crate::clock::now();
        // The host-run animations are evaluated at the step's tick before
        // its commit, so what they send is committed with the script's
        // own changes, inside the step's time (section 3.9).
        self.machine.host().animations_run();
        self.machine.host().regis_commit();
        self.step_used = self.step_used.saturating_add(crate::clock::since(began));
        self.costs.last_step = self.step_used;
        self.costs.longest_step = self.costs.longest_step.max(self.step_used);
        // The budget over a second: this step's time joins the window,
        // with what the scripts used outside a step since the last one,
        // at the tick it ended at.
        let tick = step.tick;
        let used_now = self.step_used.saturating_add(std::mem::take(&mut self.unstepped));
        let at = ended_at(tick, used_now);
        match self.second.back_mut() {
            Some((last, used)) if *last == at => *used = used.saturating_add(used_now),
            _ => self.second.push_back((at, used_now)),
        }
        self.second.retain(|(at, _)| at.saturating_add(TICKS_PER_SECOND) > tick);
        let in_second = self.window_at(tick);
        let (step_used, time) = (self.step_used, self.time);
        let figures = &mut self.machine.host().figures;
        figures.step_percent_max = figures.step_percent_max.max(percent(step_used, time.step));
        figures.second_percent = percent(in_second, time.second);
        Ok(self.machine.host().take_batch(step.sequence, &verdicts))
    }

    /// Why each context is stopped, for a `FAILED` message.
    #[must_use]
    pub fn stop_reason(&self) -> Option<FailReason> {
        self.machine.stopped().map(Stop::reason)
    }
}

/// The tick a step asked at `tick` that used `used` is counted at: the
/// ticks its own time spans after it, whole ticks of [`TICK_TIME`]. The
/// scripts' clock runs no faster than the wall clock, so the step ended
/// at this tick or later, and its time stays in the window for at least
/// a window after it ended.
fn ended_at(tick: u64, used: Duration) -> u64 {
    let spanned = used.as_nanos().checked_div(TICK_TIME.as_nanos()).unwrap_or(0);
    tick.saturating_add(u64::try_from(spanned).unwrap_or(u64::MAX))
}

/// Event 23 of a load's outcome (section 10.3): the load, its result and
/// its sounds' count; each sound's handle, its duration as four bytes,
/// its codec, its variant and whether it is local (version 3, N6), its
/// label's length and its label, or the bound's name.
fn loaded_event(load: u16, outcome: &protocol::script::sound::LoadOutcome) -> (EventKind, [i32; 4], InputPayload) {
    use protocol::script::sound::LoadOutcome;
    let result = i32::from(outcome.result().code());
    match outcome {
        LoadOutcome::Loaded(sounds) => {
            let mut bytes = Vec::new();
            for sound in sounds {
                bytes.push(sound.handle);
                bytes.extend_from_slice(&sound.duration_ms.to_be_bytes());
                bytes.extend_from_slice(&[sound.codec, sound.variant, u8::from(sound.local)]);
                bytes.push(u8::try_from(sound.label.len()).unwrap_or(u8::MAX));
                bytes.extend_from_slice(sound.label.as_bytes());
            }
            let count = i32::try_from(sounds.len()).unwrap_or(0);
            (EventKind::SOUND_LOADED, [i32::from(load), result, count, 0], InputPayload::Bytes(bytes))
        }
        LoadOutcome::Bound(bound) => (EventKind::SOUND_LOADED, [i32::from(load), result, 0, 0], InputPayload::Text(bound.clone())),
        LoadOutcome::Failed | LoadOutcome::Refused | LoadOutcome::Cancelled => (EventKind::SOUND_LOADED, [i32::from(load), result, 0, 0], InputPayload::None),
    }
}

/// Event 24 of a stream's state (section 10.3): the stream and 256 times
/// the state, the place, the length or -1, and what is held ahead; the
/// label with the state "metadata" only.
fn stream_event(state: &protocol::script::sound::StreamReport) -> (EventKind, [i32; 4], InputPayload) {
    /// The states' multiplier in the event's first number.
    const STATE_SCALE: i32 = 256;
    let first = i32::from(state.stream).saturating_add(i32::from(state.state.code()).saturating_mul(STATE_SCALE));
    let whole = |value: u32| i32::try_from(value).unwrap_or(i32::MAX);
    let duration = state.duration_ms.map_or(-1, whole);
    let payload = if state.label.is_empty() { InputPayload::None } else { InputPayload::Text(state.label.clone()) };
    (EventKind::STREAM_STATE, [first, whole(state.position_ms), duration, whole(state.buffered_ms)], payload)
}
