//! Every bound of the runner, each defined once. A bound that is the
//! script library's, the protocol's or the engine's is used by its name
//! there and not restated.

use neoteletext_core::consts::{PRESENTATION_TICKS_PER_SECOND, presentation_tick_due_us};
use neoteletext_script::limits::TICKS_PER_SECOND;

/// The mixer's rate: the sound helper's, 48 kHz.
pub const SAMPLE_RATE_HZ: u32 = 48_000;
/// The samples of one tick. The rate divides evenly by the clock's, so
/// every tick is the same number of samples and a run's sound is as long
/// as its ticks.
pub const SAMPLES_PER_TICK: usize = (SAMPLE_RATE_HZ as u64 / TICKS_PER_SECOND) as usize;
const _: () = assert!((SAMPLE_RATE_HZ as u64).is_multiple_of(TICKS_PER_SECOND));
/// When tick `tick` is due, in microseconds from the run's start: the
/// engine's own reckoning (`presentation_tick_due_us`, animation.md
/// ANIM-1), each tick's time rounded down from the exact one so that the
/// clock never drifts from the sound. A whole microseconds a tick, a
/// sixtieth of a second rounded down, ran 40 parts per million slow
/// against the [`SAMPLES_PER_TICK`] rendered for each tick, and a stream
/// fed on that clock fell behind its sound (TODO-7928).
#[must_use]
pub fn tick_due_us(tick: u64) -> u64 {
    presentation_tick_due_us(u32::try_from(tick).unwrap_or(u32::MAX))
}
const _: () = assert!(TICKS_PER_SECOND == PRESENTATION_TICKS_PER_SECOND as u64);
const _: () = assert!(MAX_RENDER_TICKS <= u32::MAX as u64);

/// The ticks a run steps when `--ticks` is not given: one second.
pub const DEFAULT_TICKS: u64 = TICKS_PER_SECOND;
/// The most ticks of one run: ten minutes of the page's clock, which
/// bounds the sound file and the time a gate can be made to spend.
pub const MAX_TICKS: u64 = 10 * 60 * TICKS_PER_SECOND;
/// The most ticks `render` steps: four hours, the longest stream a page
/// may play (`MAX_STREAM_SECONDS`, section 3.5.6), so that a stream is
/// never cut short; also what `--until-silent` stops at without
/// `--length`.
pub const MAX_RENDER_TICKS: u64 = protocol::script::sound::MAX_STREAM_SECONDS as u64 * TICKS_PER_SECOND;
/// The pictures a second `render --frames` takes when `--frame-rate` is
/// not given: every other tick, a rate every video player plays.
pub const DEFAULT_FRAME_RATE: u64 = 30;
const _: () = assert!(TICKS_PER_SECOND.is_multiple_of(DEFAULT_FRAME_RATE));
/// The ticks between two keys `--keys` presses: half a second, a person's
/// pace, so that a page has drawn what the first key asked for before
/// the next.
pub const KEY_SPACING_TICKS: u64 = TICKS_PER_SECOND / 2;
/// How long `--keys` holds each key down: a tenth of a second, a quick
/// press by a person's finger.
pub const KEY_HOLD_TICKS: u64 = TICKS_PER_SECOND / 10;
const _: () = assert!(KEY_HOLD_TICKS < KEY_SPACING_TICKS);
/// The most keys `--keys` presses.
pub const MAX_KEYS: usize = 256;
/// The level below which `--until-silent` hears silence: -60 dB below
/// full scale, a thousandth of the loudest sample, below any sound a page
/// means to be heard and above an instrument's fading tail.
pub const SILENCE_PEAK: u16 = i16::MAX.unsigned_abs() / 1_000;
/// How long the page must stay below [`SILENCE_PEAK`] for `--until-silent`
/// to stop: three seconds, longer than the gap between one sound of a
/// page and the next that its scripts start.
pub const SILENCE_HOLD_TICKS: u64 = 3 * TICKS_PER_SECOND;

/// The most snapshots of one run.
pub const MAX_SNAPSHOTS: usize = 600;

/// A WAV file's header: the RIFF, format and data chunk headers of 16-bit
/// PCM (44 bytes).
pub const WAV_HEADER_BYTES: usize = 44;
/// The bytes of one sample: 16-bit mono.
pub const BYTES_PER_SAMPLE: usize = 2;

/// The most bytes of one file passed between the two processes, either
/// way.
pub const MAX_BLOB_BYTES: usize = 64 * 1024 * 1024;
// The longest run's sound is one such file.
const _: () = assert!(MAX_TICKS * (SAMPLES_PER_TICK * BYTES_PER_SAMPLE) as u64 + WAV_HEADER_BYTES as u64 <= MAX_BLOB_BYTES as u64);
/// The most files passed in one direction: every snapshot and the few
/// fixed files beside them.
pub const MAX_BLOBS: usize = MAX_SNAPSHOTS + MAX_FOLDER_SCRIPTS + 16;
/// The most bytes of all the files passed in one direction.
pub const MAX_BLOBS_BYTES: usize = 256 * 1024 * 1024;
/// The most bytes of a passed file's name: a script's file name behind
/// the prefix a folder's scripts are passed under.
pub const MAX_BLOB_NAME_BYTES: usize = 80;
const _: () = assert!(neoteletext_core::consts::MAX_SCRIPT_NAME + 3 <= MAX_BLOB_NAME_BYTES);
/// The most script files of one folder passed to the worker: a channel
/// file names a script for at most 800 pages and sub-pages, and most
/// channels share a few between them.
pub const MAX_FOLDER_SCRIPTS: usize = 256;

/// The most bytes of a command-line argument passed to the worker, and
/// the most arguments.
pub const MAX_ARGUMENT_BYTES: usize = 4096;
/// See [`MAX_ARGUMENT_BYTES`].
pub const MAX_ARGUMENTS: usize = 64;

/// The most bytes of an input script, of one of its lines, and the most
/// events it holds.
pub const MAX_INPUT_BYTES: usize = 4 * 1024 * 1024;
/// See [`MAX_INPUT_BYTES`].
pub const MAX_INPUT_LINE_BYTES: usize = 8192;
/// See [`MAX_INPUT_BYTES`].
pub const MAX_INPUT_EVENTS: usize = 100_000;

/// The most bytes of a network file (a mock table or a recording), of
/// one of its lines, of its entries, and of the decoded bytes all its
/// entries hold together.
pub const MAX_NETWORK_FILE_BYTES: usize = 32 * 1024 * 1024;
/// See [`MAX_NETWORK_FILE_BYTES`].
pub const MAX_NETWORK_LINE_BYTES: usize = 2 * 1024 * 1024;
/// See [`MAX_NETWORK_FILE_BYTES`].
pub const MAX_NETWORK_ENTRIES: usize = 4096;
/// The most steps (lines) of one entry of a network file.
pub const MAX_NETWORK_STEPS: usize = 4096;

/// The most bytes of a channel file: the engine's bound for
/// `channel.ttx` once it holds scripts (section 12.1), 64 KiB.
pub const MAX_CHANNEL_FILE_BYTES: usize = 64 * 1024;
/// The most bytes of a page file read from a channel's folder: the
/// largest T42 file the snapshot reader takes is far smaller; a TTI file
/// of every sub-page is text of this order.
pub const MAX_PAGE_FILE_BYTES: usize = 4 * 1024 * 1024;

/// The most bytes of `expect.json`, and the most files it names.
pub const MAX_EXPECT_BYTES: usize = 256 * 1024;
/// See [`MAX_EXPECT_BYTES`].
pub const MAX_EXPECT_FILES: usize = MAX_BLOBS;

/// The most bytes of the log a run keeps: lines past it are counted and
/// dropped, so that a script that logs every tick cannot fill memory.
pub const MAX_RUN_LOG_BYTES: usize = 8 * 1024 * 1024;

/// The fixed moment a run's scripts are told it is, in seconds since
/// 1970: 1 January 2027, 00:00:00 UTC. A run never reads the real clock,
/// so that `Date` gives the same answer on every machine (departure D15).
pub const FIXED_EPOCH_SECONDS: u64 = 1_798_761_600;
/// The text the seed is made from when `--seed` is not given.
pub const DEFAULT_SEED: &str = "neoteletext-script-run";
/// The channel address a run's scripts are told when `--channel-url` is
/// not given: a name under `.test`, which RFC 6761 keeps for testing, so
/// that a run does not depend on where its folder is.
pub const DEFAULT_CHANNEL_URL: &str = "https://channel.test/";
/// The page a run opens when neither `--page` nor a channel file says.
pub const DEFAULT_PAGE: u16 = 0x100;

/// How often `--watch` looks at the files' modification times.
pub const WATCH_INTERVAL: core::time::Duration = core::time::Duration::from_millis(250);

/// The most bytes of a file's name a run asks for while it runs: a name
/// of its channel's folder, at most a few parts deep.
pub const MAX_ASKED_NAME_BYTES: usize = 1024;
/// The most bytes of one piece of a file asked for while a run runs: the
/// largest piece a sound file is given in, so one ask serves one piece.
pub const MAX_FILE_PIECE_BYTES: usize = protocol::script::sound::MAX_SOUND_PIECE_BYTES;
const _: () = assert!(protocol::script::sound::MAX_STREAM_PIECE_BYTES <= MAX_FILE_PIECE_BYTES);
/// The most bytes of rendered sound passed in one message: one second.
pub const MAX_SOUND_CHUNK_BYTES: usize = SAMPLE_RATE_HZ as usize * BYTES_PER_SAMPLE;
/// The most rounds of asks and answers between the decoder's sound keeper
/// and the runner in one step. A round answers every ask; the keeper
/// grants room for at most `STREAM_BUFFER_BYTES` of its stream, a few
/// pieces, and asks for at most `MAX_SOUND_LOADS_IN_FLIGHT` files, so a
/// step takes a handful of rounds, and a keeper that never stops asking
/// is a fault to report rather than a loop to run for ever.
pub const MAX_SOUND_ROUNDS: usize = 1024;

/// The most bytes of one file of a channel on the web a run reads:
/// what a file passed between the runner's processes may be.
pub const MAX_REMOTE_FILE_BYTES: usize = MAX_BLOB_BYTES;
/// How long a run waits for each answer of the web client while it reads
/// a channel on the web: a ceiling for a server that has stopped, not a
/// wait.
pub const REMOTE_ANSWER_WAIT: core::time::Duration = core::time::Duration::from_secs(30);

/// The version of the kept results' form, in `expect.json`: raised by
/// any change to what the runner writes for the same run (the files'
/// names, the log's or the budget's form).
pub const EXPECT_FORM: u32 = 1;

#[cfg(test)]
mod tests {
    use super::*;

    /// The decoder's clock at a tick is the time of the sound rendered by
    /// then, [`SAMPLES_PER_TICK`] a tick, rounded down to the microsecond,
    /// at every tick of the longest render (TODO-7928). A whole number of
    /// microseconds a tick, 16,666, ran 40 parts per million slow: a
    /// stream fed on that clock fell 12 milliseconds behind its sound in
    /// five minutes.
    #[test]
    fn the_clock_at_a_tick_is_the_time_of_the_sound_rendered_by_then() {
        const MICROSECONDS_PER_SECOND: u128 = 1_000_000;
        for tick in (0..MAX_RENDER_TICKS).step_by(7).chain([MAX_RENDER_TICKS]) {
            let samples = u128::from(tick) * SAMPLES_PER_TICK as u128;
            let sound_us = samples * MICROSECONDS_PER_SECOND / u128::from(SAMPLE_RATE_HZ);
            assert_eq!(u128::from(tick_due_us(tick)), sound_us, "tick {tick}");
        }
    }
}
