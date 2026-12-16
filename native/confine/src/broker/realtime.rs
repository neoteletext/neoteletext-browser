//! Real-time precedence for the sound path's two threads on Linux
//! (DEC-8106): the instrument process's render thread and the sound
//! helper's output thread, so that a busy machine delays neither.
//!
//! The model is `sandboxing.md` section 18's: a process that is not
//! confined gives a thread a confined child names the real-time class,
//! once it has found the thread among that very child's own threads by
//! the number the child knows it by. Here the broker is that process: the
//! only one not confined, the one that started both helpers and holds
//! them unreaped, so their numbers are theirs while it acts.
//! The trusted core is confined and has no system bus; the sound helper
//! names its thread, and is never trusted to say whose thread it is.
//!
//! Where the model stops, on a stock desktop, the broker goes on: a user
//! has no `RLIMIT_RTPRIO` there, so the kernel refuses, and the model's
//! thread is left at nice -10 if the user may lower nice values at all,
//! which a stock desktop does not allow either. The broker asks
//! RealtimeKit (`org.freedesktop.RealtimeKit1`), the desktop's service for
//! exactly this, as PipeWire and PulseAudio do, before it falls back to the
//! nice value, and a thread left with no precedence is said on standard
//! error, never left in silence.
//!
//! What bounds a raised thread (the decision's security analysis):
//! [`REALTIME_BOUND_US`], set on the process before any rung is tried; the
//! kernel's real-time share (`/proc/sys/kernel/sched_rt_runtime_us`, 0.95
//! of each second on the machines measured), which leaves the rest to
//! every other thread; `SCHED_RESET_ON_FORK`, so a raised thread's own
//! threads are ordinary; and one raised thread per helper, the one before
//! made ordinary again when the next is raised.

use super::server::RealtimeKit;
use crate::linux::scheduling;

/// The real-time priority asked for: the model's for real-time audio
/// (`sandboxing.md` section 18), below the sound
/// server's own, so the browser's threads never delay the server they
/// feed.
pub(crate) const PRIORITY: u8 = 8;

/// The sound server's real-time priority on a stock desktop: PipeWire's
/// `data-loop` threads ran at `SCHED_RR` 20 on the owner's desktop
/// (`ps -eLo cls,rtprio,comm` on 13 December 2026), which is RealtimeKit's
/// default ceiling (its `--max-realtime-priority`) and PipeWire's own
/// default (`rt.prio` in `libpipewire-module-rt`).
const SOUND_SERVER_PRIORITY: u8 = 20;
const _: () = assert!(PRIORITY < SOUND_SERVER_PRIORITY, "the browser's audio threads stay below the sound server's");

/// The nice value of the last rung: the model's for real-time audio
/// (`sandboxing.md` section 18).
pub(crate) const NICE: i8 = -10;

/// The nice value's limit that lets a thread reach [`NICE`] and no lower
/// (`RLIMIT_NICE`, whose ceiling on the nice value is 20 minus the limit,
/// `getrlimit(2)`): 30.
const NICE_LIMIT: u64 = NICE_LIMIT_FOR_ZERO + NICE.unsigned_abs() as u64;
/// `RLIMIT_NICE`'s value whose ceiling is nice 0.
const NICE_LIMIT_FOR_ZERO: u64 = 20;
const _: () = assert!(NICE < 0, "the last rung lowers the nice value");

/// The most precedence a confined helper of `role` may give itself, as
/// its `RLIMIT_RTPRIO` and `RLIMIT_NICE`, lowered by the helper itself as
/// it confines itself (DEC-8106). Only the two threads of the sound path are
/// ever raised, by the broker, and the kernel checks the target's own
/// limits when it is asked, so the sound helper and the instrument process
/// keep [`PRIORITY`] and [`NICE`] where the user has them; every other
/// helper keeps none, so that a desktop granting its user real-time
/// priority (an `audio` group's `limits.conf`) does not grant it to a
/// decoder, a script host or a fetcher.
pub(crate) fn precedence_ceilings(role: crate::Role) -> (u64, u64) {
    if matches!(role, crate::Role::Sound | crate::Role::Instruments) { (u64::from(PRIORITY), NICE_LIMIT) } else { (0, 0) }
}

/// The longest a raised thread may run without blocking before the kernel
/// kills it (`RLIMIT_RTTIME`, set soft and hard), in microseconds: the
/// render budget's ladder (`sound/src/audio.rs`) steps down after
/// `DEGRADE_AFTER_BUFFERS`, 2, late device buffers of the usual 480
/// frames, 10 milliseconds each, and a page of nine devices has ten steps
/// (one halving of voices, then one stop per device), so 2 x 10 ms x 10 =
/// 200 milliseconds: the ladder has done all it can before the kernel
/// acts. It is also RealtimeKit's ceiling (`RTTimeUSecMax`, 200,000 by
/// default), which refuses a process whose bound is higher or unset, and
/// the value PipeWire and PulseAudio set on themselves.
pub(crate) const REALTIME_BOUND_US: u64 = 200_000;

/// RealtimeKit's default `RTTimeUSecMax`, which the bound must not pass.
const REALTIME_KIT_MOST_US: u64 = 200_000;
const _: () = assert!(REALTIME_BOUND_US <= REALTIME_KIT_MOST_US, "RealtimeKit refuses a process whose bound is above its own");

/// The calls of each rung, which a test replaces.
pub(crate) trait Rungs {
    /// Sets the process's real-time bound, soft and hard.
    fn limit(&mut self, process: u32, microseconds: u64) -> Result<(), String>;
    /// Gives the thread `SCHED_RR` at `priority` through the kernel.
    fn round_robin(&mut self, thread: u32, priority: u8) -> Result<(), String>;
    /// Asks RealtimeKit to give the thread `SCHED_RR` at `priority`.
    fn realtime_kit(&mut self, process: u32, thread: u32, priority: u8) -> Result<(), String>;
    /// Gives the thread the nice value `nice`.
    fn renice(&mut self, thread: u32, nice: i8) -> Result<(), String>;
}

/// What precedence a thread was given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Raised {
    /// `SCHED_RR` at [`PRIORITY`], by the kernel at the broker's call.
    Kernel,
    /// `SCHED_RR` at [`PRIORITY`], by RealtimeKit.
    RealtimeKit {
        /// Why the kernel refused.
        refused: String,
    },
    /// Nice [`NICE`], not real time.
    Nice {
        /// Why each real-time rung refused.
        refused: String,
    },
    /// Nothing.
    Refused(String),
}

/// Tries each rung in turn: the bound first, and with it set, the kernel,
/// then RealtimeKit; then, or with no bound, the nice value.
pub(crate) fn raise(rungs: &mut impl Rungs, process: u32, thread: u32) -> Raised {
    // No real-time policy without its bound.
    let real_time = if let Err(reason) = rungs.limit(process, REALTIME_BOUND_US) {
        format!("its real-time bound could not be set ({reason})")
    } else {
        let kernel = match rungs.round_robin(thread, PRIORITY) {
            Ok(()) => return Raised::Kernel,
            Err(reason) => reason,
        };
        match rungs.realtime_kit(process, thread, PRIORITY) {
            Ok(()) => return Raised::RealtimeKit { refused: kernel },
            Err(reason) => format!("the kernel refused ({kernel}), and so did RealtimeKit ({reason})"),
        }
    };
    match rungs.renice(thread, NICE) {
        Ok(()) => Raised::Nice { refused: real_time },
        Err(reason) => Raised::Refused(format!("{real_time}; nice {NICE} was refused too ({reason})")),
    }
}

/// The system's rungs.
struct System<'a> {
    kit: &'a RealtimeKit,
}

impl Rungs for System<'_> {
    fn limit(&mut self, process: u32, microseconds: u64) -> Result<(), String> {
        scheduling::limit_realtime(process, microseconds).map_err(|error| error.to_string())
    }

    fn round_robin(&mut self, thread: u32, priority: u8) -> Result<(), String> {
        scheduling::round_robin(thread, i32::from(priority)).map_err(|error| error.to_string())
    }

    fn realtime_kit(&mut self, process: u32, thread: u32, priority: u8) -> Result<(), String> {
        (self.kit)(process, thread, u32::from(priority))
    }

    fn renice(&mut self, thread: u32, nice: i8) -> Result<(), String> {
        scheduling::renice(thread, i32::from(nice)).map_err(|error| error.to_string())
    }
}

/// Whether a thread left with no precedence was said, so it is said once.
static REFUSAL_SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Says on standard error what `who`, thread `thread` in the broker's
/// process namespace, was given: each thread raised once, and a refusal
/// once in all.
fn say(who: &str, thread: u32, raised: &Raised) {
    match raised {
        Raised::Kernel => eprintln!("neoteletext: {who} (thread {thread}) runs in real time through the kernel, SCHED_RR {PRIORITY}"),
        Raised::RealtimeKit { refused } => {
            eprintln!("neoteletext: {who} (thread {thread}) runs in real time through rtkit, SCHED_RR {PRIORITY} (the kernel refused: {refused})");
        }
        Raised::Nice { refused } => eprintln!("neoteletext: {who} (thread {thread}) runs at nice {NICE}, not in real time: {refused}"),
        Raised::Refused(reason) => {
            if !REFUSAL_SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
                eprintln!("neoteletext: {who} (thread {thread}) has no precedence over other programs, and the sound may break up on a busy machine: {reason}");
            }
        }
    }
}

/// The thread raised for one helper, in the broker's process namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RaisedThread {
    /// The process whose thread it is.
    pub process: u32,
    /// The thread.
    pub thread: u32,
}

/// Gives the sound helper's thread `reported`, its number in the helper's
/// process namespace, real-time precedence: the sound helper is the one
/// child of `waiter`, the process the broker started, and the thread must
/// be one of that child's own. `before`, the thread raised for this helper
/// before, is made ordinary again first if it is still the helper's.
///
/// # Errors
/// When the thread is no thread of the sound helper, or `/proc` cannot be
/// read.
pub(crate) fn raise_sound_output(waiter: u32, reported: u32, before: Option<RaisedThread>, kit: &RealtimeKit) -> Result<RaisedThread, String> {
    let helper = scheduling::only_child(waiter).map_err(|error| format!("the sound helper: {error}"))?;
    let thread = scheduling::thread_of(helper, reported)
        .map_err(|error| format!("the sound helper's threads: {error}"))?
        .ok_or_else(|| format!("thread {reported} is no thread of the sound helper"))?;
    // Still the waiter's child, so its number was not another's while its
    // threads were read.
    if scheduling::only_child(waiter).ok() != Some(helper) {
        return Err(String::from("the sound helper ended while its thread was looked for"));
    }
    if let Some(before) = before.filter(|before| before.process == helper && before.thread != thread) {
        make_ordinary(before);
    }
    let raised = raise(&mut System { kit }, helper, thread);
    say("the sound helper's output thread", thread, &raised);
    Ok(RaisedThread { process: helper, thread })
}

/// Gives the instrument process `process`, the broker's own child, real-
/// time precedence for its render thread, which is its only thread, the
/// one its number names (it has no process namespace of its own).
///
/// # Errors
/// When `/proc` does not show that thread as the process's.
pub(crate) fn raise_instruments(process: u32, kit: &RealtimeKit) -> Result<(), String> {
    match scheduling::thread_of(process, process) {
        Ok(Some(thread)) if thread == process => {
            let raised = raise(&mut System { kit }, process, thread);
            say("the instrument process's render thread", thread, &raised);
            Ok(())
        }
        Ok(_) => Err(format!("process {process}'s main thread was not found")),
        Err(error) => Err(format!("the instrument process's threads: {error}")),
    }
}

/// Makes the thread raised before ordinary again, if it is still its
/// process's: a helper keeps one raised thread at most.
fn make_ordinary(before: RaisedThread) {
    if matches!(scheduling::thread_of(before.process, before.thread), Ok(Some(thread)) if thread == before.thread)
        && let Err(error) = scheduling::ordinary(before.thread)
    {
        eprintln!("neoteletext: thread {} could not be made ordinary again: {error}", before.thread);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test")]
mod tests {
    use super::*;

    /// A rung's call, as the fake heard it.
    #[derive(Debug, PartialEq, Eq)]
    enum Call {
        Limit(u32, u64),
        RoundRobin(u32, u8),
        RealtimeKit(u32, u32, u8),
        Renice(u32, i8),
    }

    /// Rungs that each answer as told, the bound, the kernel, RealtimeKit
    /// and the nice value in that order, and note their calls in order.
    struct Fake {
        calls: Vec<Call>,
        granted: [bool; 4],
    }

    impl Fake {
        fn new(granted: [bool; 4]) -> Self {
            Self { calls: Vec::new(), granted }
        }
    }

    fn answer(granted: bool, what: &str) -> Result<(), String> {
        if granted { Ok(()) } else { Err(format!("{what} refused")) }
    }

    impl Rungs for Fake {
        fn limit(&mut self, process: u32, microseconds: u64) -> Result<(), String> {
            self.calls.push(Call::Limit(process, microseconds));
            answer(self.granted[0], "limit")
        }
        fn round_robin(&mut self, thread: u32, priority: u8) -> Result<(), String> {
            self.calls.push(Call::RoundRobin(thread, priority));
            answer(self.granted[1], "kernel")
        }
        fn realtime_kit(&mut self, process: u32, thread: u32, priority: u8) -> Result<(), String> {
            self.calls.push(Call::RealtimeKit(process, thread, priority));
            answer(self.granted[2], "kit")
        }
        fn renice(&mut self, thread: u32, nice: i8) -> Result<(), String> {
            self.calls.push(Call::Renice(thread, nice));
            answer(self.granted[3], "nice")
        }
    }

    /// DEC-8106: the bound is set on the process before any rung is tried,
    /// and the rungs are tried in the model's order with RealtimeKit
    /// between them: the kernel, RealtimeKit, then nice -10, each only
    /// when the one before refused. Fails to compile on the code before
    /// it, which raised no thread.
    #[test]
    fn the_bound_comes_first_and_the_rungs_in_order() {
        let (process, thread) = (40, 41);
        let limit = Call::Limit(process, REALTIME_BOUND_US);
        let kernel = Call::RoundRobin(thread, PRIORITY);
        let kit = Call::RealtimeKit(process, thread, PRIORITY);
        let nice = Call::Renice(thread, NICE);

        let mut fake = Fake::new([true, true, true, true]);
        assert_eq!(raise(&mut fake, process, thread), Raised::Kernel);
        assert_eq!(fake.calls, [Call::Limit(process, REALTIME_BOUND_US), Call::RoundRobin(thread, PRIORITY)]);

        let mut fake = Fake::new([true, false, true, true]);
        assert_eq!(raise(&mut fake, process, thread), Raised::RealtimeKit { refused: String::from("kernel refused") });
        assert_eq!(fake.calls, [Call::Limit(process, REALTIME_BOUND_US), Call::RoundRobin(thread, PRIORITY), Call::RealtimeKit(process, thread, PRIORITY)]);

        let mut fake = Fake::new([true, false, false, true]);
        assert!(matches!(raise(&mut fake, process, thread), Raised::Nice { .. }));
        assert_eq!(fake.calls, [limit, kernel, kit, nice]);

        let mut fake = Fake::new([true, false, false, false]);
        let Raised::Refused(reason) = raise(&mut fake, process, thread) else { panic!("every rung refused") };
        assert!(reason.contains("kernel refused") && reason.contains("kit refused") && reason.contains("nice refused"), "{reason}");
    }

    /// DEC-8106: with no bound, no real-time rung is tried at all; the nice
    /// value, which needs none, still is.
    #[test]
    fn no_real_time_without_its_bound() {
        let mut fake = Fake::new([false, true, true, true]);
        let Raised::Nice { refused } = raise(&mut fake, 7, 8) else { panic!("nice without a bound") };
        assert!(refused.contains("limit refused"), "{refused}");
        assert_eq!(fake.calls, [Call::Limit(7, REALTIME_BOUND_US), Call::Renice(8, NICE)]);
    }

    /// DEC-8106: a thread of another process is refused, though the sound
    /// helper names its number, and nothing is raised: here this test's
    /// process is the waiter, a shell its only child, and the number named
    /// is a thread of this process, not of the shell. The shell's child
    /// keeps the bound it inherited from this process, which in a GNOME
    /// session is already RealtimeKit's 200,000 microseconds and elsewhere
    /// none.
    #[test]
    fn a_thread_of_another_process_is_refused() {
        static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let inherited = scheduling::realtime_limit(std::process::id()).unwrap();
        let mut shell = std::process::Command::new("sh").args(["-c", "sleep 30 & wait"]).spawn().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while scheduling::only_child(shell.id()).is_err() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let sleep = scheduling::only_child(shell.id()).unwrap();
        let kit = |_: u32, _: u32, _: u32| {
            ASKED.store(true, std::sync::atomic::Ordering::Relaxed);
            Err(String::from("not asked"))
        };
        let refused = raise_sound_output(shell.id(), std::process::id(), None, &kit).unwrap_err();
        assert!(refused.contains("no thread of the sound helper"), "{refused}");
        assert!(!ASKED.load(std::sync::atomic::Ordering::Relaxed), "nothing was asked for");
        assert_eq!(scheduling::realtime_limit(sleep).unwrap(), inherited, "no bound was set");
        shell.kill().unwrap();
        shell.wait().unwrap();
        let _ = std::process::Command::new("kill").arg(sleep.to_string()).status();
    }
}
