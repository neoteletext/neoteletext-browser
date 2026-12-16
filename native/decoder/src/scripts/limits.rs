//! The bounds the decoder holds over a channel's scripts as the authority
//! (the script API's specification sections 10.5 and 10.6): a script host
//! holds each of these too, so that an author is told at the call, but a
//! script host that has been subverted cannot be relied on to count, so
//! one that passes any of them here is failed (TODO-7293 step 5).
//!
//! The script library names the same bounds (`neoteletext_script::limits`
//! and its renderers' modules), which this process may not link
//! (requirement 1.3): the script-host program's tests hold each pair
//! equal.

use neoteletext_rules::limits::TICKS_PER_SECOND;

/// The most bytes from a script file's start to the end of its manifest
/// (`MAX_MANIFEST_BYTES`, section 3.1).
pub const MAX_MANIFEST_BYTES: usize = 4096;
/// The most bytes of renderer output of every kind a channel's scripts
/// may give in any second of ticks (`MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND`,
/// section 10.5): four batches at their bound.
///
/// Measured on 16 December 2026 (limits audit R-5, DEC-8338, DEC-8220:
/// set from the processor time it protects), by the ignored test
/// `a_second_of_output_at_the_rate_is_applied_in_the_time_measured`, a
/// release build on chunko: the decoder's time to apply a second's output
/// at this rate, four batches of 261,120 bytes, is 4.1 ms of teletext
/// rows, 58.7 ms of ReGIS drawings of short lines, 402.6 ms of ReGIS
/// drawings of text, and 957.8 ms of NAPLPS text. NAPLPS drawing is held
/// to its own meter ([`NAPLPS_DRAWING_WORK_PER_SECOND`]), but no meter
/// holds a script's ReGIS batches (the rebuild meter holds only a
/// terminal begun afresh), so this rate is what bounds them: at 1 MiB a
/// second, ReGIS text already costs 0.4 s of a chunko core a second
/// (about 1.8 s of oldvga's, by the 4.4 ratio of the NAPLPS measurements
/// below). It is kept at 1 MiB, not raised: a raise waits for a meter on
/// the ReGIS renderer's work for a script's batches, after which teletext
/// alone, at 4.1 ms a MiB, would let it rise many times (rdm TODO-8367).
pub const MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND: usize = 1024 * 1024;
const _: () = assert!(MAX_SCRIPT_OUTPUT_BYTES_PER_SECOND >= protocol::script::batch::MAX_BATCH_BYTES, "a batch at its bound is within a second's output");
// A page's NAPLPS generations have no count of ticks between them
// (DEC-8338; TODO-7754 step 5 withdrew `NAPLPS_REPAINT_TICKS`, 30 ticks,
// here and in the script library in one change): a generation's drawing
// is held by the drawing meter below, its terminal begun afresh by the
// rebuild meter and its composing by the repaint meter (REQ-7617), which
// measure what it costs; a count of ticks measured nothing, and only a
// subverted script host ever met this copy of it.
/// The NAPLPS renderer's work a channel's scripts may have it do in a
/// second of ticks, drawing what they append to the open page's stream
/// (`NAPLPS_DRAWING_WORK_PER_SECOND`; DEC-8009 item 2, REQ-7743 item 2: the
/// processor time the decoder draws for, measured as the renderer's own
/// work units, `naplps::Terminal::work_spent`). It replaced a rate of
/// 262,144 bytes a second (`NAPLPS_MAX_BYTES_PER_SECOND`), a guess from an
/// early prototype: a few bytes can fill the screen many times, and a
/// page of thin lines was held back at a quarter of its time.
///
/// Derivation, on the renderer's measurements, which the decoder's
/// rebuild and repaint meters rest on too (`crate::naplps`): one whole
/// `WORK_CAP` of drawing takes 2.33 seconds on oldvga, the low-end
/// reference machine (Intel Core i3-4130, release build, 6 December 2026,
/// the renderer's `tests/work.rs`; 514 to 542 milliseconds on chunko, 3
/// December 2026), so a unit of drawing is about 35 nanoseconds there.
/// A channel's scripts are given a quarter of one of its cores for the
/// drawing they cause, as the rebuild meter gives a channel's pictures
/// about a quarter of a core of the machine it was measured on: a
/// quarter second of drawing a second, `WORK_CAP × 25 ÷ 233`, about
/// 7,120,000 units, some 13 whole-screen fills of the 960 by 540 raster.
///
/// Measured against the most demanding page (DEC-8338, the limits audit's
/// row N-11): Reef Minute (neoteletext-channel-naplpsdemo page 108), over
/// the channel's whole game in the standalone runner (`test/runs/108.in`,
/// 4,720 ticks, 16 December 2026, chunko; the renderer's work units, the
/// same in every build), had the renderer draw at most 6,841,010 units in
/// any 60 ticks, 96.1 % of this figure, all in its first 8 ticks as it
/// draws its picture (within the second the meter holds); after its first
/// second at most 57,474 units (0.8 %). It does not bind, so it is kept.
///
/// STILL TO BE MEASURED on oldvga, unreachable on 16 December 2026: the
/// drawing time of a second of this work there, which the derivation
/// takes to be a quarter second.
pub const NAPLPS_DRAWING_WORK_PER_SECOND: u64 = naplps::limits::WORK_CAP * NAPLPS_CORE_SHARE_PERCENT / NAPLPS_WORK_CAP_CENTISECONDS;
/// The share of one of oldvga's cores, in hundredths, that a channel's
/// scripts may have the NAPLPS renderer draw for them (a quarter).
const NAPLPS_CORE_SHARE_PERCENT: u64 = 25;
/// The time one whole `WORK_CAP` of drawing takes on oldvga, in
/// hundredths of a second: 2.33 seconds (the NAPLPS renderer's
/// `WORK_CAP`, measured on 6 December 2026).
const NAPLPS_WORK_CAP_CENTISECONDS: u64 = 233;
/// The most drawing work the meter holds in hand: one second's, so that
/// what is not spent in a quiet second is not saved up for a burst
/// longer than a second's share, as the repaint meter holds a second's.
pub const NAPLPS_DRAWING_WORK_HELD: u64 = NAPLPS_DRAWING_WORK_PER_SECOND;
const _: () = assert!(NAPLPS_DRAWING_WORK_PER_SECOND > 0 && NAPLPS_DRAWING_WORK_PER_SECOND < naplps::limits::WORK_CAP);
/// The most redefinitions of one colour entry in any second of ticks
/// (`MAX_COLOUR_SETS_PER_SECOND`): three flashes, the most that is safe
/// for a viewer (the security review's finding S-10).
pub const MAX_COLOUR_SETS_PER_SECOND: usize = 6;
/// The most navigations a script may ask in any second of ticks
/// (`MAX_NAVIGATIONS_PER_SECOND`).
pub const MAX_NAVIGATIONS_PER_SECOND: usize = 2;
/// The ticks a rate's second holds.
pub const SECOND_TICKS: u64 = TICKS_PER_SECOND as u64;
/// The most pointers followed at once (`MAX_POINTERS`, section 4.4): the
/// bound of the trusted core's pointer order, by its name.
pub const MAX_POINTERS: usize = protocol::decoder::script::MAX_POINTERS as usize;
/// The most input events that wait for a step (`MAX_QUEUED_EVENTS`,
/// section 4.7): the rule table's bound, by its name.
pub const MAX_QUEUED_EVENTS: usize = neoteletext_rules::limits::MAX_QUEUED_EVENTS;
/// The most script files a channel's decoder keeps whole: the channel's
/// and one for each page it may show at once.
pub const MAX_SCRIPTS_HELD: usize = 1 + protocol::MAX_TABS;
/// The API version a script is written for is at least this (section 3.1).
pub const FIRST_API: u16 = 1;
/// The most pages whose own file's script name is remembered: every page
/// a channel may name a script for (the engine's `MAX_SCRIPT_PAGES`).
pub const MAX_NAMED_PAGES: usize = neoteletext_web::scripts::MAX_SCRIPT_PAGES;

/// The code of the `fault` event for animation that was slowed, a
/// repaint held back for a later tick (RULE-48's fault 8; ANIM-16), and
/// the name a script is told with it.
pub const FAULT_ANIMATION_SLOWED: (i32, &str) = (8, "ANIMATION_SLOWED");
/// The code and name of the `fault` event for an animation operation
/// that did nothing: on a target that does not exist, on one more object
/// than may hold state, or a cycle more than may run (ANIM-16).
pub const FAULT_ANIMATION_SKIPPED: (i32, &str) = (9, "ANIMATION_SKIPPED");
