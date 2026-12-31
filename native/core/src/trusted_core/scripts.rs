//! The script hosts and the relay (`neoteletext-common/docs/script-api.md`
//! section 11.1; DEC-7266, TODO-7292): a channel's scripts run in a
//! confined process of their own, which the broker starts for the trusted
//! core, one for each (tab, channel), which is each of the core's
//! channels. The core stands between that process, the channel's decoder
//! and the partition's web client, and relays their messages **by kind
//! and length alone**: it reads no payload of the script link's or the
//! web client's messages, as it reads no page's bytes
//! (`protocol::script::relay`).
//!
//! - **Started** when the channel's decoder writes the script link's
//!   HELLO, which is how it reports that a script is to run.
//! - **Ended** when the decoder says SHUTDOWN, when the decoder itself is
//!   ended or replaced (its channel sleeps, or leaves its tab), and when
//!   the browser ends.
//! - **Killed** when it writes a kind it may not, when what it asks of
//!   the network was not allowed it, when it owes an answer to a step or
//!   a close and has said nothing for so long that it is taken for hung
//!   (`STEP_HUNG_AFTER`, or `START_HUNG_AFTER` after an opening: a
//!   backstop on the wall clock, far past any time a busy machine makes
//!   an honest one take), when more than [`MAX_STEPS_UNANSWERED`] wait, when
//!   it stops reading and what waits for it passes the bound on a
//!   process's pipe (`neoteletext::outbox::MAX_QUEUED_BYTES`), and when
//!   it says FAILED, after which a script host has nothing more to do.
//! - **Not started again.** A channel whose script host was killed, ended
//!   by itself or said FAILED has its scripts stopped until the viewer
//!   reloads, which makes a new channel (section 3.1). Its decoder is
//!   told with a FAILED of the trusted core's own, the only message of
//!   the script link the core ever writes.
//!
//! What a script host owes is counted by kind: every STEP and every
//! `CONTEXT_CLOSE` relayed to a script host is answered by exactly one
//! BATCH (`native/script-host/src/lib.rs`).

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::Arc;
use std::sync::mpsc::Sender;
use std::time::Instant;

use confine::broker::{Broker, Exit, Helper, Program};
use neoteletext::outbox::Outbox;
#[cfg(all(test, unix))]
pub(super) use neoteletext::script_network::NETWORK_DRAIN;
use neoteletext::script_network::{Asked, NetworkClaim};
use protocol::console::Level;
use protocol::script::relay::{HostOutput, LinkKind, MAX_STEPS_UNANSWERED, Relayed, STEP_DEADLINE, Silence, read_host_output};
use protocol::script::{ContextId, FailReason, FromScriptHost, MAX_LOG_CHARS, write_to_decoder};

use super::processes::{Decoder, end, end_aside, relay, spawn};
use super::{Core, Event};

mod reports;
mod sound;
mod web;

/// The most script hosts alive at once, browser-wide (the
/// specification's `MAX_SCRIPT_HOSTS`, section 10.6; DEC-7282 item 8):
/// one for each tab there may be. Each is a helper of the broker's,
/// counted in `processes::HELPERS_NEEDED`.
pub(super) const MAX_SCRIPT_HOSTS: usize = protocol::MAX_TABS;

/// The exit status of a script host its own watchdog ended, because an
/// entry into the script engine was still running past its limit
/// (section 3.2 rule 5(b)): the script library's `WATCHDOG_EXIT_STATUS`,
/// which this program does not link (requirement 1.3); a test of the
/// script-host program holds the two equal.
pub(super) const WATCHDOG_EXIT_STATUS: i32 = 70;

/// How long a script host that was told to end has before it is killed:
/// it has only to read one message and leave.
const END_WAIT: std::time::Duration = std::time::Duration::from_millis(200);

/// How long the warning that a page's file was not found is held for
/// the page's script to come (TODO-7419): the script is the fetcher's
/// next request after the page's, so this is the time one request may
/// take with room to spare, and only delays a true warning.
pub(super) const REFUSAL_HELD: std::time::Duration = std::time::Duration::from_secs(5);
/// The status of a file that is not found (RFC 9110 section 15.5.5).
pub(super) const NOT_FOUND: u16 = 404;
/// The most warnings held so at once.
const MAX_HELD_REFUSALS: usize = 16;

/// One channel's script host.
struct ScriptHost {
    child: Helper,
    input: Outbox,
    /// Which of the channel's script hosts this is.
    generation: u64,
    /// The decoder it serves, by its generation: a decoder that replaces
    /// that one knows nothing of this process, which is ended with it.
    decoder: u64,
    /// It has said READY.
    ready: bool,
    /// The steps and closes relayed to it and not yet answered, the
    /// opening it may still be starting, and when it last answered: by
    /// which it is taken for hung (`protocol::script::relay::Silence`).
    silence: Silence,
    /// Whether the decoder reported that a context of it has the network
    /// (section 11.1), without which none of its requests is relayed, and
    /// the drain after the claim went (TODO-7420).
    network: NetworkClaim,
}

impl ScriptHost {
    /// When it is taken for hung, if it owes an answer: it has said
    /// nothing for `STEP_HUNG_AFTER`, or `START_HUNG_AFTER` after an
    /// opening (DEC-7357 as revised). A backstop on the wall clock, for
    /// a script host that can no longer say anything: one whose script
    /// runs too long stops it itself and says so, and one that is given
    /// no processor on a busy machine is not at fault.
    fn due(&self) -> Option<Instant> {
        self.silence.hung_at()
    }

    /// Ends it at once.
    fn kill(mut self) {
        drop(self.input);
        drop(self.child.stdin.take());
        end_aside(self.child);
    }
}

/// What the trusted strip may say of a channel's scripts (section 3.1;
/// the indication itself is work package F5's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(any(all(test, unix), feature = "interaction")),
    expect(dead_code, reason = "read by the gate of a script's page (`script_gate.rs`), which a build without typing has none of")
)]
pub(super) enum ScriptState {
    /// The channel has no script host.
    None,
    /// Its scripts run.
    Running,
    /// Its scripts were stopped, for this reason, until it is reloaded.
    Stopped(FailReason),
}

/// Every channel's script host, and the web clients their requests go to.
#[derive(Default)]
pub(super) struct Scripts {
    hosts: BTreeMap<u32, ScriptHost>,
    /// The channels whose scripts were stopped, and why: none is started
    /// for them again.
    stopped: BTreeMap<u32, FailReason>,
    /// What each channel's scripts claim, as its decoder last reported.
    claims: BTreeMap<u32, protocol::decoder::script::ScriptClaims>,
    /// The channels whose script host said it stopped, noted by the
    /// relay, whose decoder has not yet said why, and since when.
    unexplained: BTreeMap<u32, Instant>,
    /// The warnings held for page files that were not found, until the
    /// page's script comes or does not: the channel, the page, the line
    /// and when it was held.
    held_refusals: Vec<(u32, u16, String, Instant)>,
    /// The decoder of each channel that was told what its scripts'
    /// contexts are told, by its generation: a decoder that replaces it
    /// is told again before its first script.
    told: BTreeMap<u32, u64>,
    /// The scripts each channel's decoder was given, whole, for a decoder
    /// that replaces it: the channel's own and its newest pages'.
    kept: BTreeMap<u32, Vec<reports::Kept>>,
    /// Each channel's sound-file loads and stream opens in the current
    /// second (section 10.5).
    sound_rates: BTreeMap<u32, sound::Counted>,
    /// The trusted core's own requests of the scripts' stream files.
    streams: sound::StreamRequests,
    web: web::WebClients,
}

/// Why a channel's scripts stopped, in the browser's own words for the
/// Log tab (TODO-7410): nothing a page wrote.
pub(super) const fn reason_words(reason: FailReason) -> &'static str {
    match reason {
        FailReason::Time => "a time limit was passed",
        FailReason::Memory => "a memory limit was passed",
        FailReason::Stack => "the stack limit was passed",
        FailReason::Trap => "the script engine stopped",
        FailReason::Failures => "too many callbacks failed one after another",
        FailReason::Link => "a message between the browser's own parts was refused, or a bound the browser holds was passed",
        FailReason::Viewer => "the viewer stopped the page's program",
    }
}

/// `text` as a line of the developer log, which a FAILED carries.
fn log_line(text: &str) -> String {
    text.chars().filter(|character| !character.is_control()).take(MAX_LOG_CHARS).collect()
}

/// Whether `exit` is a script host's end by its own watchdog: the text
/// the system gives the status, which is all the broker passes on, is
/// compared with the text it gives that status, so nothing is parsed.
fn ended_by_its_watchdog(exit: &Exit) -> bool {
    #[cfg(unix)]
    let status = {
        use std::os::unix::process::ExitStatusExt as _;
        // wait(2): an exit status is the second byte of what `wait` gives.
        std::process::ExitStatus::from_raw(WATCHDOG_EXIT_STATUS << 8)
    };
    #[cfg(windows)]
    let status = {
        use std::os::windows::process::ExitStatusExt as _;
        std::process::ExitStatus::from_raw(WATCHDOG_EXIT_STATUS.unsigned_abs())
    };
    !exit.success && exit.text == Exit::from(status).text
}

/// Starts a script host for `channel`, whose messages arrive as events.
fn start_host(broker: &Arc<Broker>, channel: u32, generation: u64, decoder: u64, events: Sender<Event>) -> Result<ScriptHost, String> {
    let mut child = spawn(broker, Program::ScriptHost, &[], false)?;
    let output = child.stdout.take().ok_or("the script host has no output")?;
    let input = Outbox::new(child.stdin.take().ok_or("the script host has no input")?);
    relay(
        output,
        read_host_output,
        events,
        move |said| Event::ScriptSaid(channel, generation, said),
        move |end| Event::ScriptHostEnded(channel, generation, end),
    );
    Ok(ScriptHost { child, input, generation, decoder, ready: false, silence: Silence::default(), network: NetworkClaim::default() })
}

impl Core {
    /// What the strip may say of `channel`'s scripts.
    #[cfg_attr(
        not(any(all(test, unix), feature = "interaction")),
        expect(dead_code, reason = "read by the gate of a script's page (`script_gate.rs`), which a build without typing has none of")
    )]
    pub(super) fn script_state(&self, channel: u32) -> ScriptState {
        match (self.scripts.stopped.get(&channel), self.scripts.hosts.contains_key(&channel)) {
            (Some(reason), _) => ScriptState::Stopped(*reason),
            (None, true) => ScriptState::Running,
            (None, false) => ScriptState::None,
        }
    }

    /// When the program of `channel` counts as running long, if its script
    /// host owes an answer: [`STEP_DEADLINE`] after the host began on the
    /// oldest step or close it owes (`Silence::working_since`), the time
    /// after which the page already goes on without the answer. The
    /// trusted strip then shows the key that stops the program
    /// (script-api.md section 4.6). It is what the trusted core already
    /// keeps of the host, so a script cannot make it say otherwise; a
    /// callback that long is on its way to the script host's interrupt
    /// (`INTERRUPT_TIME_LIMIT`, DEC-8035) and the runaway bound
    /// (REQ-7744 item 3).
    #[cfg_attr(
        not(any(all(test, unix), feature = "interaction")),
        expect(dead_code, reason = "read by the gate of a script's page (`script_gate.rs`), which a build without typing has none of")
    )]
    pub(super) fn script_late_at(&self, channel: u32) -> Option<Instant> {
        let host = self.scripts.hosts.get(&channel)?;
        host.silence.working_since()?.checked_add(STEP_DEADLINE)
    }

    /// The decoder of `channel` reported whether a context of its scripts
    /// has the network (section 11.1: "it relays the network kinds only
    /// for a context the decoder reported with `network: true` and only
    /// while `ChannelPolicy::network_allowed()` holds"). A web channel
    /// and a page opened from disk each have a partition to ask through
    /// (DEC-7315 version 2); a channel with none has no network whatever
    /// its decoder says.
    pub(super) fn script_network(&mut self, channel: u32, reported: bool) {
        let served = self.partition_of(channel).is_some();
        if let Some(host) = self.scripts.hosts.get_mut(&channel) {
            host.network.reported(reported && served, Instant::now());
        }
    }

    /// A decoder wrote a message of the script link for its script host.
    pub(super) fn script_asked(&mut self, channel: u32, decoder: u64, asked: &Relayed) {
        if self.decoders.get(&channel).map(Decoder::generation) != Some(decoder) {
            return;
        }
        let kind = asked.link_kind();
        // A channel whose scripts were stopped is told so again when its
        // decoder, or a new decoder of it, greets; nothing is started.
        if self.scripts.stopped.contains_key(&channel) {
            if kind == Some(LinkKind::Hello) {
                self.tell_scripts_stopped(channel, "the scripts of this channel were stopped and stay stopped until it is reloaded");
            }
            return;
        }
        if kind == Some(LinkKind::Hello) && !self.scripts.hosts.contains_key(&channel) {
            if self.scripts.hosts.len() >= MAX_SCRIPT_HOSTS {
                return self.stop_scripts(channel, FailReason::Memory, "MAX_SCRIPT_HOSTS: as many script processes run as the browser allows");
            }
            self.generation = self.generation.wrapping_add(1);
            let started = self.broker().map(Arc::clone).and_then(|broker| start_host(&broker, channel, self.generation, decoder, self.events.clone()));
            match started {
                Ok(host) => {
                    self.note(Level::Info, Some(channel), &format!("script host: confined: {}", host.child.report));
                    self.scripts.hosts.insert(channel, host);
                }
                Err(error) => return self.stop_scripts(channel, FailReason::Link, &error),
            }
        }
        let Some(host) = self.scripts.hosts.get_mut(&channel) else { return };
        let now = Instant::now();
        match kind {
            Some(LinkKind::Step | LinkKind::ContextClose) => host.silence.asked(now),
            Some(LinkKind::ContextOpen | LinkKind::Source) => host.silence.opening(now),
            _ => {}
        }
        let behind = host.silence.owed() > MAX_STEPS_UNANSWERED;
        let passed = host.input.write_all(asked.frame()).and_then(|()| host.input.flush());
        if behind {
            return self.stop_scripts(channel, FailReason::Time, "the script host fell too many steps behind and was ended");
        }
        if passed.is_err() {
            return self.stop_scripts(channel, FailReason::Link, "the script host stopped reading and was ended");
        }
        if kind == Some(LinkKind::Shutdown) {
            self.end_script_host(channel);
        }
    }

    /// A script host wrote a message: for its decoder, or for its web
    /// client. Its payload is not read.
    pub(super) fn script_said(&mut self, channel: u32, generation: u64, said: HostOutput) {
        let Some(host) = self.scripts.hosts.get_mut(&channel).filter(|host| host.generation == generation) else { return };
        match said {
            HostOutput::ToDecoder(relayed) => {
                match relayed.link_kind() {
                    Some(LinkKind::Ready) => host.ready = true,
                    Some(LinkKind::Batch) => host.silence.answered(Instant::now()),
                    _ => {}
                }
                let decoder = host.decoder;
                if let Some(decoder) = self.decoders.get_mut(&channel).filter(|running| running.generation() == decoder) {
                    // A decoder that cannot be written to has stopped; its
                    // reader reports that.
                    let _ = decoder.pass(relayed.frame());
                }
                // A script host that said FAILED has stopped its container
                // for good and has nothing more to do (section 3.1).
                if relayed.link_kind() == Some(LinkKind::Failed) {
                    // The relay reads no payload and knows no reason: the
                    // decoder, which read the message, says why next, and
                    // the Log has one line for the stop, with its reason
                    // (TODO-7426).
                    self.scripts.unexplained.insert(channel, Instant::now());
                    self.scripts_stopped(channel, FailReason::Trap, "the script host said its scripts stopped", false);
                }
            }
            HostOutput::Request(relayed) => {
                match host.network.asked(protocol::web::starts_request(relayed.kind()), Instant::now()) {
                    Asked::Relay => {}
                    Asked::Drop => return,
                    Asked::Stop => {
                        return self.stop_scripts(
                            channel,
                            FailReason::Link,
                            "the script host asked for the network, which its scripts do not have, and was ended",
                        );
                    }
                }
                if let Err(error) = self.relay_request(channel, relayed) {
                    self.stop_scripts(channel, FailReason::Link, &error);
                }
            }
        }
    }

    /// A script host's output ended, or broke the protocol.
    pub(super) fn script_host_ended(&mut self, channel: u32, generation: u64, reason: Option<String>) {
        if self.scripts.hosts.get(&channel).map(|host| host.generation) != Some(generation) {
            // One the trusted core ended itself has nothing more to say.
            return;
        }
        if let Some(reason) = reason {
            return self.stop_scripts(channel, FailReason::Link, &format!("the script host wrote what it may not and was ended: {reason}"));
        }
        // It ended untold. How says why: its watchdog's status is a time
        // limit passed. It is waited for aside, since the broker holds its
        // one channel through a wait.
        let Some(mut host) = self.scripts.hosts.remove(&channel) else { return };
        self.web_tab_closes(channel);
        drop(host.input);
        drop(host.child.stdin.take());
        let events = self.events.clone();
        let decoder = host.decoder;
        std::thread::spawn(move || {
            let _ = host.child.kill();
            let exit = host.child.wait().unwrap_or_else(|error| Exit { success: false, text: error.to_string(), past_memory_bound: false });
            let _ = events.send(Event::ScriptHostExited(channel, decoder, exit));
        });
    }

    /// A script host that ended untold has been waited for.
    pub(super) fn script_host_exited(&mut self, channel: u32, decoder: u64, exit: &Exit) {
        if self.scripts.stopped.contains_key(&channel) || self.decoders.get(&channel).map(Decoder::generation) != Some(decoder) {
            return;
        }
        if exit.past_memory_bound {
            // On macOS the broker holds the script host's memory from
            // outside and ends it past its bound (DEC-7828): the stop is
            // the memory limit's, as a limit the kernel holds is.
            self.scripts_stopped(channel, FailReason::Memory, &format!("the script host passed its memory bound and was ended ({exit})"), true);
        } else if ended_by_its_watchdog(exit) {
            self.scripts_stopped(channel, FailReason::Time, "a script ran past its time limit and its process was ended by its watchdog", true);
        } else {
            self.scripts_stopped(channel, FailReason::Link, &format!("the script host ended ({exit})"), true);
        }
    }

    /// Kills `channel`'s script host and stops its scripts until the
    /// channel is reloaded.
    pub(super) fn stop_scripts(&mut self, channel: u32, reason: FailReason, text: &str) {
        self.scripts_stopped(channel, reason, text, true);
    }

    /// The channel's decoder said why its scripts stopped, in the script
    /// host's own reason and words (TODO-7410). When the trusted core had
    /// already noted the stop from the relay, which reads no payload and
    /// so knows only that a script host said it stopped, the reason is
    /// the decoder's from now on and the Log tab is told it: the reason
    /// in the browser's own words, and the script host's text beside it,
    /// untrusted, cleaned and bounded as a line of the log.
    pub(super) fn script_stop_explained(&mut self, channel: u32, reason: FailReason, text: &str) {
        let Some(kept) = self.scripts.stopped.get_mut(&channel) else { return };
        let unexplained = self.scripts.unexplained.remove(&channel).is_some();
        if *kept == reason && !unexplained {
            return;
        }
        *kept = reason;
        let said = log_line(text);
        self.log(
            Level::Error,
            Some(channel),
            &format!("the scripts of channel {channel} were stopped: {}; the script host said: {said}", reason_words(reason)),
        );
    }

    /// Notes that `channel`'s scripts have stopped for good, ends its
    /// script host if it still runs, and, with `tell`, tells its decoder.
    fn scripts_stopped(&mut self, channel: u32, reason: FailReason, text: &str, tell: bool) {
        if let Some(host) = self.scripts.hosts.remove(&channel) {
            host.kill();
        }
        self.web_tab_closes(channel);
        if self.scripts.stopped.insert(channel, reason).is_some() {
            return;
        }
        // The reason in the browser's own words, and what was said with
        // it when that says more (TODO-7426: the viewer's stop said the
        // same thing twice).
        if self.scripts.unexplained.contains_key(&channel) {
            return;
        }
        let (words, text) = (reason_words(reason), log_line(text));
        let more = if text.is_empty() || text == words { String::new() } else { format!(": {text}") };
        self.log(Level::Error, Some(channel), &format!("the scripts of channel {channel} were stopped: {words}{more}"));
        if tell {
            self.tell_scripts_stopped_for(channel, reason, &text);
        }
    }

    /// Tells `channel`'s decoder that its scripts are stopped, for the
    /// reason kept.
    fn tell_scripts_stopped(&mut self, channel: u32, text: &str) {
        let reason = self.scripts.stopped.get(&channel).copied().unwrap_or(FailReason::Link);
        self.tell_scripts_stopped_for(channel, reason, text);
    }

    /// The one message of the script link the trusted core writes: a
    /// FAILED of its own, for the container as a whole, which the channel
    /// context stands for.
    fn tell_scripts_stopped_for(&mut self, channel: u32, reason: FailReason, text: &str) {
        let mut frame = Vec::new();
        if write_to_decoder(&mut frame, &FromScriptHost::Failed { context: ContextId::Channel, reason, text: log_line(text) }).is_ok()
            && let Some(decoder) = self.decoders.get_mut(&channel)
        {
            let _ = decoder.pass(&frame);
        }
    }

    /// Ends `channel`'s script host, told or about to be: its input is
    /// closed, and it is killed if it has not left by [`END_WAIT`]. The
    /// channel's scripts are not marked stopped: a decoder that starts
    /// again starts them again.
    fn end_script_host(&mut self, channel: u32) {
        let Some(mut host) = self.scripts.hosts.remove(&channel) else { return };
        self.web_tab_closes(channel);
        drop(host.input);
        drop(host.child.stdin.take());
        std::thread::spawn(move || {
            std::thread::sleep(END_WAIT);
            end(&mut host.child);
        });
    }

    /// Holds the warning that `page`'s file was not found (TODO-7419):
    /// the fetcher asks for a page's file before its script, so the
    /// script of a JavaScript page, which rightly has no file, comes
    /// next. More than [`MAX_HELD_REFUSALS`] say the oldest at once.
    pub(super) fn refusal_held(&mut self, channel: u32, page: u16, line: String) {
        self.scripts.held_refusals.retain(|(held, of, _, _)| (*held, *of) != (channel, page));
        if self.scripts.held_refusals.len() >= MAX_HELD_REFUSALS {
            let (held, _, line, _) = self.scripts.held_refusals.remove(0);
            self.log(Level::Warning, Some(held), &line);
        }
        self.scripts.held_refusals.push((channel, page, line, Instant::now()));
    }

    /// The script of `page` came: the page is a JavaScript page, and the
    /// warning held for its missing file is never said.
    pub(super) fn refusal_withdrawn(&mut self, channel: u32, page: u16) {
        self.scripts.held_refusals.retain(|(held, of, _, _)| (*held, *of) != (channel, page));
    }

    /// No script comes for `page`: the warning held for it is said now.
    pub(super) fn refusal_stands(&mut self, channel: u32, page: u16) {
        self.refusals_said(|held, of, _| (held, of) == (channel, page));
    }

    fn refusals_said(&mut self, which: impl Fn(u32, u16, Instant) -> bool) {
        let (said, kept): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.scripts.held_refusals).into_iter().partition(|(channel, page, _, at)| which(*channel, *page, *at));
        self.scripts.held_refusals = kept;
        for (channel, _, line, _) in said {
            self.log(Level::Warning, Some(channel), &line);
        }
    }

    /// When the first script host must have answered, if any is asked.
    pub(super) fn scripts_due_at(&self) -> Option<Instant> {
        let held = self.scripts.held_refusals.iter().filter_map(|(_, _, _, at)| at.checked_add(REFUSAL_HELD));
        let held = held.chain(self.scripts.unexplained.values().filter_map(|at| at.checked_add(STEP_DEADLINE))).min();
        self.scripts.hosts.values().flat_map(|host| [host.due(), host.network.drain_due()]).flatten().chain(held).min()
    }

    /// The scripts' timed work, and their keeping in step with the
    /// decoders: a script host past its deadline is killed (section
    /// 11.1), and one whose decoder was ended or replaced is ended with
    /// it.
    pub(super) fn scripts_tick(&mut self, now: Instant) {
        // A stop whose decoder never said why is said without a reason.
        let silent: Vec<u32> =
            self.scripts.unexplained.iter().filter(|(_, at)| now.saturating_duration_since(**at) >= STEP_DEADLINE).map(|(&channel, _)| channel).collect();
        for channel in silent {
            self.scripts.unexplained.remove(&channel);
            self.log(Level::Error, Some(channel), &format!("the scripts of channel {channel} were stopped: the script host said its scripts stopped"));
        }
        // A page whose file was not found and whose script has not come
        // in time is a page that is missing: the warning is said.
        self.refusals_said(|_, _, at| now.saturating_duration_since(at) >= REFUSAL_HELD);
        // A script host whose contexts gave the network up has had its
        // time to finish: whatever its web client still holds for it is
        // ended, so that nothing of a page outlives it but a keepalive
        // request, which the web client itself bounds.
        let drained: Vec<u32> = self.scripts.hosts.iter_mut().filter_map(|(&channel, host)| host.network.drain_ended(now).then_some(channel)).collect();
        for channel in drained {
            self.web_tab_closes(channel);
        }
        let late: Vec<u32> = self.scripts.hosts.iter().filter(|(_, host)| host.due().is_some_and(|due| now >= due)).map(|(&channel, _)| channel).collect();
        for channel in late {
            self.stop_scripts(channel, FailReason::Time, "STEP_HUNG_AFTER: the script host answered nothing for too long, was taken for hung and was ended");
        }
        let orphaned: Vec<u32> = self
            .scripts
            .hosts
            .iter()
            .filter(|(channel, host)| self.decoders.get(channel).map(Decoder::generation) != Some(host.decoder))
            .map(|(&channel, _)| channel)
            .collect();
        for channel in orphaned {
            self.end_script_host(channel);
        }
        // A channel no tab holds any more is forgotten: a reload made a
        // new one.
        if !self.scripts.stopped.is_empty() {
            let open: Vec<u32> = self.session.all_tabs().map(|tab| tab.channel.id).collect();
            self.scripts.stopped.retain(|channel, _| open.contains(channel));
        }
    }

    /// Ends every script host and web client: the browser is ending.
    pub(super) fn end_scripts(&mut self) {
        for (_, host) in std::mem::take(&mut self.scripts.hosts) {
            host.kill();
        }
        self.scripts.web.end_all();
    }
}

#[cfg(all(test, unix, feature = "interaction"))]
mod loading_tests;
#[cfg(all(test, unix, feature = "interaction"))]
mod scriptdemo_tests;
#[cfg(all(test, unix))]
mod tests;
