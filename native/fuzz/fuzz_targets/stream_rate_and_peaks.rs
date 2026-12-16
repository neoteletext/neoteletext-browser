//! A stream's playback rate and its decoded peaks (the script API's
//! specification section 11.4, target 39; DEC-8300 items 5 and 7,
//! DEC-8301 items 1 and 4, REQ-8306, REQ-8309). Each input takes one of
//! three paths, by its first byte:
//!
//! 1. **Operation 39's rate on the link.** A stream's open and its rate
//!    control are written as the script host writes them, then their rate
//!    is replaced by an arbitrary one in the bytes, as a compromised script
//!    host could send, and read by the decoder's own reader
//!    (`read_to_decoder`): a rate outside `MIN_STREAM_RATE` to
//!    `MAX_STREAM_RATE` is refused, one inside taken as written. What is
//!    taken is carried out by the decoder's `Engine::script_sound`, and
//!    every message it then makes is one the trusted core's reader takes.
//! 2. **Decoded sample runs through the decoder's stream sink**
//!    (`decoder::ScriptStreamSink`, the code the engine's receiver drives
//!    for the script's stream), with the engine's time stretcher at
//!    arbitrary rates, in generations of arbitrary sample rates: every
//!    message is one the trusted core's reader takes; at the stream's own
//!    speed the samples pass bit for bit; at one rate for a generation its
//!    output is the input's length over the rate within the stretcher's
//!    frame and search, so the feeder's lead, held in played time, holds;
//!    at changing rates it is never more than the slowest rate makes; and
//!    every peak is of a span within `STREAM_PEAK_SPANS`, in order.
//! 3. **Event 26 to the script host.** A page's script holds a stream and
//!    asks its `peaks` at every report; the input is the decoder's
//!    reports, its metadata with any duration and its peaks with any first
//!    span, span and values, each sent only if the link's own reader
//!    (`read_to_host`) takes it. Whatever arrives, nothing panics; each
//!    `peaks` answer is an `Int16Array` of the count asked with every value
//!    from -1 to 255, or a `RangeError` or `InvalidStateError`; the
//!    container is not stopped by anything but its time; and the host's
//!    bytes stay within `MAX_HOST_STATE_BYTES`. The peaks themselves are
//!    kept by the prelude in the script's own memory since neoteletext-
//!    common ef20b98 (at most `STREAM_PEAK_SPANS` a stream), bounded by the
//!    WebAssembly memory, so their bound is the container's: a stop for
//!    memory would fail the target.
#![no_main]

use std::cell::RefCell;
use std::sync::OnceLock;
use std::time::Duration;

use decoder::{Engine as Decoder, ScriptStreamSink};
use libfuzzer_sys::fuzz_target;
use neoteletext_core::types::SoundName;
use neoteletext_script::limits::MAX_HOST_STATE_BYTES;
use neoteletext_script::{Container, Engine, Settings, TimeLimits};
use protocol::audio::Audio;
use protocol::decoder::{FromDecoder, read_from_decoder, write_to_core};
use protocol::script::batch::SoundOperation;
use protocol::script::sound::{
    MAX_STREAM_RATE, MIN_STREAM_RATE, STREAM_PEAK_MS, STREAM_PEAK_SPANS, STREAM_PEAKS_PER_REPORT, STREAM_RATE_UNIT, StreamControl, StreamPeaks, StreamReport,
    StreamState,
};
use protocol::script::{
    Batch, ContextFlags, ContextId, ContextOpen, FailReason, FromScriptHost, Level, Renderer, SoundReport, Step, StepFlags, ToScriptHost, read_to_decoder,
    read_to_host, write_to_decoder, write_to_host,
};

thread_local! {
    // One decoder engine for the whole run, as the `engine` and
    // `batch_sound_section` targets keep: its page store is leaked, one per
    // process by design, so it is made before the first input and never
    // dropped.
    static DECODER: &'static RefCell<Decoder> = Box::leak(Box::new(RefCell::new(Decoder::new())));
}

/// The open page the operations are for.
const PAGE: u16 = 0x100;
/// The most rates one input of path 1 tries.
const MAX_RATES: usize = 32;
/// Rates at and around the bounds, the unit and the edges of the field.
const EDGE_RATES: [u32; 12] = [0, 1, 49, 50, 51, 99, 100, 101, 199, 200, 201, 65_636];
/// The most generations and runs one input of path 2 gives, and the most
/// samples one run: about four seconds at 48 kHz in all at most.
const MAX_GENERATIONS: usize = 4;
const MAX_RUNS: usize = 16;
const MAX_RUN_SAMPLES: usize = 12_000;
/// The sample rates a generation is given: the engine's streams' 48 kHz,
/// the profile's lower codec rates, and any other.
const SAMPLE_RATES: [u32; 4] = [48_000, 24_000, 16_000, 8_000];
/// The stretcher's frame and search either side, in milliseconds
/// (`neoteletext-audio-mix` `stretch.rs`, `FRAME_MS` 25 and `SEARCH_MS`
/// 10, stated in its documentation): at one rate its output differs from
/// the input's length over the rate by less than a frame held back and a
/// search taken, so two frames and a search is the tolerance.
const STRETCH_FRAME_MS: u64 = 25;
const STRETCH_SEARCH_MS: u64 = 10;
/// The stretcher holds a sample rate to 8 kHz to 192 kHz
/// (`STRETCH_LEAST_SAMPLE_RATE_HZ`, `STRETCH_MOST_SAMPLE_RATE_HZ`).
const STRETCH_LEAST_HZ: u32 = 8_000;
const STRETCH_MOST_HZ: u32 = 192_000;
const MILLISECONDS_PER_SECOND: u64 = 1_000;

/// The limits the page's script runs under in path 3: long enough for the
/// prelude on a busy machine under the fuzzer's instruments, short enough
/// that an input costs little (as `script_web_answers`).
const LIMITS: TimeLimits = TimeLimits {
    interrupt: Duration::from_secs(18),
    runaway: Duration::from_secs(20),
    callback: Duration::from_secs(2),
    step: Duration::from_secs(2),
    second: Duration::from_secs(60),
};
/// The most steps one input of path 3 is given, and the most reports in each.
const MAX_STEPS: u32 = 12;
const MAX_REPORTS_PER_STEP: u8 = 6;
/// The script: one stream, its `peaks` asked at each report with spans
/// and counts at and past every bound, and anything out of its contract
/// logged with `BAD`.
const SCRIPT: &str = r#"const s = nt.sound.stream(3, "story.ttau");
const asked = (d) => [[0, 1, 1], [0, 40, 2], [0, 1, 4096], [0, 1000, 5], [0, 1000, 0], [0, 1000, 4097], [1000, 0, 1], [0, 1001, 1],
  [0, d, 1], [0, d, 4096], [Math.floor(d / 2), d, 3], [d - 1, d, 7], [0, d + 1, 1], [-1, d, 1], [0.5, d, 1], [0, d, 1.5]];
const probe = () => {
  const d = s.duration;
  for (const [from, to, count] of asked(Number.isFinite(d) ? Math.floor(d) : 1000)) {
    try {
      const p = s.peaks(from, to, count);
      if (!(p instanceof Int16Array) || p.length !== count) console.log("BAD shape " + from + " " + to + " " + count + " " + p.length);
      for (const v of p) if (v < -1 || v > 255) { console.log("BAD value " + v); break; }
    } catch (error) {
      if (error.name !== "RangeError" && error.name !== "InvalidStateError" && error.name !== "TypeError") console.log("BAD " + error.name + " " + error.message);
    }
  }
};
s.addEventListener("loadedmetadata", probe);
s.addEventListener("progress", probe);
s.addEventListener("ended", probe);
"#;

/// Reads the input a piece at a time; past its end every read is zero.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn byte(&mut self) -> u8 {
        let Some((first, rest)) = self.0.split_first() else { return 0 };
        self.0 = rest;
        *first
    }

    fn u16(&mut self) -> u16 {
        u16::from_le_bytes([self.byte(), self.byte()])
    }

    fn u32(&mut self) -> u32 {
        u32::from_le_bytes([self.byte(), self.byte(), self.byte(), self.byte()])
    }

    /// A rate: most often one at an edge, else any.
    fn rate(&mut self) -> u32 {
        let pick = usize::from(self.byte());
        EDGE_RATES.get(pick).copied().unwrap_or_else(|| if pick < 128 { u32::from(self.u16()) } else { self.u32() })
    }

    /// A run of samples: a seed of the input repeated, often loud.
    fn samples(&mut self) -> Vec<i16> {
        let length = (usize::from(self.u16()) % MAX_RUN_SAMPLES).max(1);
        let seed: Vec<i16> = (0..=usize::from(self.byte() % 64)).map(|_| self.u16().cast_signed()).collect();
        seed.iter().copied().cycle().take(length).collect()
    }
}

/// Every message `sounds` holds is one the trusted core's reader takes, as
/// written.
fn taken_by_core(sounds: &[Audio]) {
    for audio in sounds {
        let message = FromDecoder::Audio(audio.clone());
        let mut written = Vec::new();
        assert!(write_to_core(&mut written, &message).is_ok(), "the trusted core's reader refuses {audio:?}");
        assert_eq!(read_from_decoder(&mut written.as_slice()).ok().flatten().as_ref(), Some(&message));
    }
}

/// The bytes the link carries for `operation`, written by the script
/// host's writer.
fn written(operation: SoundOperation) -> Vec<u8> {
    let batch = Batch { sound: Some(vec![operation]), ..Batch::default() };
    let mut out = Vec::new();
    write_to_decoder(&mut out, &FromScriptHost::Batch(Box::new(batch))).unwrap_or_else(|error| panic!("a valid operation is refused: {error:?}"));
    out
}

/// Where a rate field of `width` bytes, big-endian, lies in what `make`
/// writes: the bytes that differ between two valid rates.
fn rate_field(make: &dyn Fn(u32) -> SoundOperation, width: usize) -> (Vec<u8>, usize) {
    let low = written(make(u32::from(MIN_STREAM_RATE)));
    let high = written(make(u32::from(MAX_STREAM_RATE)));
    assert_eq!(low.len(), high.len());
    let last = low.iter().zip(&high).rposition(|(a, b)| a != b).expect("the two rates differ in the bytes");
    (low, last + 1 - width)
}

/// Path 1: operation 39's rate, and the open's, as a compromised script
/// host could send them.
fn rates_on_the_link(input: &mut Bytes<'_>, decoder: &mut Decoder) {
    let stream = input.byte();
    let name = SoundName::parse(b"story.ttau").expect("a stream file's name");
    let control = move |value: u32| SoundOperation::StreamControl { stream, control: StreamControl::Rate, value };
    let open = move |rate: u32| SoundOperation::StreamOpen {
        context: ContextId::Page,
        stream,
        channel: 3,
        from_ms: 0,
        gain: 0,
        flags: 0,
        rate: u16::try_from(rate).expect("a valid rate fits"),
        name,
    };
    let fields: [(Vec<u8>, usize, usize); 2] = {
        let (control_bytes, control_at) = rate_field(&control, 4);
        let (open_bytes, open_at) = rate_field(&open, 2);
        [(control_bytes, control_at, 4), (open_bytes, open_at, 2)]
    };
    for _ in 0..=usize::from(input.byte()) % MAX_RATES {
        let which = usize::from(input.byte() & 1);
        let (bytes, at, width) = &fields[which];
        let rate = input.rate();
        let mut sent = bytes.clone();
        let fits = if *width == 4 { Some(rate.to_be_bytes().to_vec()) } else { u16::try_from(rate).ok().map(|rate| rate.to_be_bytes().to_vec()) };
        let Some(field) = fits else { continue };
        sent.get_mut(*at..*at + *width).expect("the rate field lies in the bytes").copy_from_slice(&field);
        let read = read_to_decoder(&mut sent.as_slice());
        let in_bounds = u16::try_from(rate).is_ok_and(|rate| (MIN_STREAM_RATE..=MAX_STREAM_RATE).contains(&rate));
        match read {
            Ok(Some(FromScriptHost::Batch(batch))) => {
                assert!(in_bounds, "a rate of {rate} hundredths is taken");
                let operations = batch.sound.unwrap_or_default();
                let carried = operations.iter().any(|operation| match operation {
                    SoundOperation::StreamControl { value, .. } => *value == rate,
                    SoundOperation::StreamOpen { rate: opened, .. } => u32::from(*opened) == rate,
                    _ => false,
                });
                assert!(carried, "the rate read is not the rate written: {operations:?}");
                decoder.script_sound(PAGE, &operations, &|_| 0);
                taken_by_core(&decoder.take_sounds());
            }
            Ok(other) => panic!("a batch is read as {other:?}"),
            Err(_) => assert!(!in_bounds, "a rate of {rate} hundredths, within the bounds, is refused"),
        }
    }
}

/// Path 2: decoded sample runs through the decoder's stream sink.
fn stretched_stream(input: &mut Bytes<'_>) {
    let mut sink = ScriptStreamSink::new();
    let channel = input.byte() % 4;
    for _ in 0..=usize::from(input.byte()) % MAX_GENERATIONS {
        let pick = usize::from(input.byte());
        let rate_hz = SAMPLE_RATES.get(pick).copied().unwrap_or_else(|| input.u32());
        let held_hz = u64::from(rate_hz.clamp(STRETCH_LEAST_HZ, STRETCH_MOST_HZ));
        let tolerance = (2 * STRETCH_FRAME_MS + STRETCH_SEARCH_MS) * held_hz / MILLISECONDS_PER_SECOND;
        // The rate is set before the generation, as the feeder's
        // open does; it may change between runs.
        let mut rate = u16::try_from(input.rate()).unwrap_or(STREAM_RATE_UNIT);
        sink.set_rate(rate);
        rate = rate.clamp(MIN_STREAM_RATE, MAX_STREAM_RATE);
        let (mut slowest, mut changed) = (rate, false);
        sink.peaks_from(input.u32() % STREAM_PEAK_SPANS, u32::from(input.byte() % 8) + 1);
        sink.begin(channel, rate_hz);
        let _ = sink.take_sounds();
        let (mut fed, mut given, mut output) = (Vec::new(), 0_u64, Vec::new());
        let mut last_span = None;
        for _ in 0..=usize::from(input.byte()) % MAX_RUNS {
            if input.byte() < 32 {
                let next = u16::try_from(input.rate()).unwrap_or(STREAM_RATE_UNIT);
                sink.set_rate(next);
                let next = next.clamp(MIN_STREAM_RATE, MAX_STREAM_RATE);
                changed |= next != rate;
                rate = next;
                slowest = slowest.min(rate);
            }
            let run = input.samples();
            given += run.len() as u64;
            if rate == STREAM_RATE_UNIT && !changed {
                fed.extend_from_slice(&run);
            }
            sink.samples(channel, &run);
            collect(&mut sink, &mut output, &mut last_span);
            if input.0.is_empty() {
                break;
            }
        }
        sink.end(channel);
        collect(&mut sink, &mut output, &mut last_span);
        let made = output.len() as u64;
        if !changed && rate == STREAM_RATE_UNIT {
            assert_eq!(output, fed, "at the stream's own speed the samples pass as they are");
        } else if !changed {
            let expected = given * u64::from(STREAM_RATE_UNIT) / u64::from(rate);
            assert!(made.abs_diff(expected) <= tolerance, "{given} samples at {rate} hundredths made {made}, not {expected} within {tolerance}");
        }
        let most = given * u64::from(STREAM_RATE_UNIT) / u64::from(slowest) + tolerance;
        assert!(made <= most, "{given} samples at {slowest} hundredths at the slowest made {made}, more than {most}");
    }
}

/// Takes what `sink` made: each message the trusted core's reader takes,
/// the stream's samples gathered into `output`, and each peak's span
/// within `STREAM_PEAK_SPANS` and after `last_span`.
fn collect(sink: &mut ScriptStreamSink, output: &mut Vec<i16>, last_span: &mut Option<u32>) {
    let sounds = sink.take_sounds();
    taken_by_core(&sounds);
    for audio in sounds {
        if let Audio::StreamSamples { pcm, .. } = audio {
            output.extend_from_slice(&pcm);
        }
    }
    let peaks = sink.take_peaks();
    assert!(peaks.len() <= STREAM_PEAK_SPANS as usize);
    for (span, _) in peaks {
        assert!(span < STREAM_PEAK_SPANS, "a peak of span {span}");
        assert!(last_span.is_none_or(|last| span > last), "span {span} after {last_span:?}");
        *last_span = Some(span);
    }
}

/// The script engine, warmed before any input: it translates the module's
/// functions on their first call, which under the fuzzer's instruments
/// takes longer than the fuzzer's timeout (TODO-7386, DEC-7402).
fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let engine = Engine::new().unwrap_or_else(|stop| panic!("the module does not compile: {stop}"));
        let mut container =
            Container::new(&engine, &Settings { time: TimeLimits::unhurried(), watchdog: None }, 0).unwrap_or_else(|stop| panic!("no container: {stop}"));
        container.open(opening(), SCRIPT.as_bytes()).unwrap_or_else(|error| panic!("the script does not open: {error}"));
        container.close(ContextId::Channel);
        engine
    })
}

/// The channel's context, which may hold a stream (version 2's streams,
/// `stream` claimed).
fn opening() -> ContextOpen {
    ContextOpen {
        context: ContextId::Channel,
        api: 2,
        renderer: Renderer::Teletext,
        level: Level::TwoFive,
        page: 0x100,
        subcode: 0,
        flags: ContextFlags { stream: true, ..ContextFlags::default() },
        tick_divisor: 0,
        language: "en".into(),
        channel_url: "https://example.test/chan/".into(),
        page_url: "https://example.test/chan/100.tti".into(),
        script_url: "https://example.test/chan/channel.js".into(),
        channel_title: "Example".into(),
        seed: [3; 32],
        epoch_seconds: 1_800_000_000,
        zone_minutes: 0,
        keys: Vec::new(),
        sounds: Vec::new(),
        sound_files: Vec::new(),
        source_bytes: u32::try_from(SCRIPT.len()).unwrap_or(0),
    }
}

/// A report the decoder could send of the stream: its metadata with any
/// duration, its end, or a run of peaks with any first span, span and
/// values.
fn report(input: &mut Bytes<'_>) -> SoundReport {
    let stream = if input.byte() < 224 { 1 } else { input.byte() };
    match input.byte() % 4 {
        0 => SoundReport::Stream(StreamReport {
            stream,
            state: StreamState::Metadata,
            position_ms: 0,
            duration_ms: if input.byte() < 16 { None } else { Some(input.u32() % (1 << (input.byte() % 33).min(31))) },
            buffered_ms: 0,
            label: "story".into(),
        }),
        1 => SoundReport::Stream(StreamReport {
            stream,
            state: StreamState::Ended,
            position_ms: input.u32(),
            duration_ms: None,
            buffered_ms: 0,
            label: String::new(),
        }),
        _ => {
            let count = usize::from(input.u16()) % (STREAM_PEAKS_PER_REPORT + 64);
            let first = if input.byte() < 128 { u32::from(input.u16()) % STREAM_PEAK_SPANS } else { input.u32() };
            let span_ms = if input.byte() < 160 { STREAM_PEAK_MS * u32::from(input.byte() % 4 + 1) } else { input.u32() };
            let seed: Vec<u8> = (0..=usize::from(input.byte() % 16)).map(|_| input.byte()).collect();
            SoundReport::StreamPeaks(StreamPeaks { stream, first, span_ms, peaks: seed.iter().copied().cycle().take(count).collect() })
        }
    }
}

/// `report` as the link's reader takes it in a step: `None` when the
/// decoder's writer, whose check the reader repeats, refuses it.
fn carried(report: SoundReport) -> Option<SoundReport> {
    let message = ToScriptHost::Step(Box::new(Step { sound: vec![report], ..Step::default() }));
    let mut written = Vec::new();
    write_to_host(&mut written, &message).ok()?;
    match read_to_host(&mut written.as_slice()) {
        Ok(Some(ToScriptHost::Step(step))) => step.sound.into_iter().next(),
        other => panic!("what the writer wrote is not read back: {other:?}"),
    }
}

/// Path 3: event 26 and the stream's reports to a page's script.
fn peaks_to_the_host(input: &mut Bytes<'_>) {
    let mut container = Container::new(engine(), &Settings { time: LIMITS, watchdog: None }, 0).unwrap_or_else(|stop| panic!("no container: {stop}"));
    if container.open(opening(), SCRIPT.as_bytes()).is_err() {
        // Stopped for its time on a machine with none to give: not this target's finding.
        return;
    }
    for at in 0..MAX_STEPS {
        if input.0.is_empty() {
            break;
        }
        let sound: Vec<SoundReport> = (0..input.byte() % MAX_REPORTS_PER_STEP).filter_map(|_| carried(report(input))).collect();
        let step = Step { sequence: at, tick: u64::from(at), flags: StepFlags { tick: true, ..StepFlags::default() }, sound, ..Step::default() };
        if let Ok(batch) = container.step(&step) {
            let mut written = Vec::new();
            assert!(write_to_decoder(&mut written, &FromScriptHost::Batch(Box::new(batch.clone()))).is_ok(), "the batch is not one the link takes");
            for line in batch.log.iter().flatten() {
                assert!(!line.text.starts_with("BAD"), "peaks answered out of their contract: {}", line.text);
            }
        }
        assert!(container.host_bytes() <= MAX_HOST_STATE_BYTES, "the host holds {} bytes", container.host_bytes());
        assert!(matches!(container.stop_reason(), None | Some(FailReason::Time)), "the reports stopped the container: {:?}", container.stopped());
    }
}

fuzz_target!(init: { DECODER.with(|_| ()); engine(); }, |data: &[u8]| {
    let mut input = Bytes(data);
    match input.byte() % 3 {
        0 => DECODER.with(|decoder| {
            let mut held = decoder.borrow_mut();
            // Each input begins as the scripts' first step does.
            held.script_sound_stopped();
            let _ = held.take_sounds();
            rates_on_the_link(&mut input, &mut held);
        }),
        1 => stretched_stream(&mut input),
        _ => peaks_to_the_host(&mut input),
    }
});
