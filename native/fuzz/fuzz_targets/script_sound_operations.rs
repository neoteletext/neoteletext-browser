//! Version 3's sound operations through the script library's host (the
//! script API's specification section 11.4, target 29; TODO-7831):
//! arbitrary calls of operations 22 to 28 and 30 to 35 with arbitrary
//! whole numbers and payloads, from either context, interleaved with
//! steps, pauses, contexts closing and opening, refusals and the render
//! budget's ladder, and watched values reported. Nothing panics; nothing leaves that the
//! family's own interface (`watch::accepts`) refuses; every setup block is
//! one the engine's reader takes whole, within `MOST_BLOCK_BYTES`; no
//! message names a local sound not started and still playing; no step
//! sends more than `SOUND_COMMAND_BUDGET` commands, a time past
//! `MOST_AT`, or a watch list past `MAX_WATCH_ITEMS` or with more than
//! `MAX_WATCHED` metered values; and a refused call changes nothing.
#![no_main]

use std::collections::BTreeMap;

use libfuzzer_sys::fuzz_target;
use neoteletext_audio_instruments::midi::MOST_BLOCK_BYTES;
use neoteletext_audio_instruments::midi::block::{Events, Read, check};
use neoteletext_audio_instruments::midi::{ChannelMessage, Message};
use neoteletext_audio_instruments::watch;
use neoteletext_script::host::{Host, Payload, Reply};
use neoteletext_script::limits::{MAX_WATCH_ITEMS, MAX_WATCHED, MOST_AT, SOUND_COMMAND_BUDGET};
use neoteletext_script::ops::{EventKind, Op};
use protocol::script::batch::{SoundOperation, is_metered};
use protocol::script::{ContextFlags, ContextId, ContextOpen, FromScriptHost, Level, Refusal, Renderer, SoundReport, write_to_decoder};

/// The most commands one input gives.
const MAX_COMMANDS: usize = 512;
/// The longest payload one call gives: past the longest setup list a
/// start takes (`MOST_BLOCK_BYTES`), so that its bound is reached.
const MAX_PAYLOAD: usize = 4096;
/// Whole numbers at the edges of the operations' ranges: channels, gains,
/// fades, the families' codes, MIDI data and statuses, register IDs, a
/// note's ticks.
const EDGES: [i32; 20] = [0, 1, -1, 3, 4, 5, 12, 19, 24, 25, 27, 28, 100, 101, 127, 128, 0x90, 0xF0, 10_000, i32::MIN];
/// The sound operations of version 3, the only ones this target calls.
const OPERATIONS: [Op; 13] = [
    Op::SOUND_GAIN,
    Op::SYNTH_SYSEX,
    Op::SOUND_WATCH,
    Op::SOUND_CLEAR,
    Op::PATCH_PACK,
    Op::PATCH_UNPACK,
    Op::SOUND_BUDGET,
    Op::SOUND_PLAY,
    Op::SOUND_STOP,
    Op::SYNTH_START,
    Op::SYNTH_MIDI,
    Op::SYNTH_NOTE,
    Op::SYNTH_STOP,
];

/// Reads the input a piece at a time; past its end every read is zero.
struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn byte(&mut self) -> u8 {
        let Some((first, rest)) = self.0.split_first() else { return 0 };
        self.0 = rest;
        *first
    }

    fn int(&mut self) -> i32 {
        match self.byte() {
            choice @ 0..=99 => i32::from(choice),
            choice @ 100..=219 => EDGES[usize::from(choice) % EDGES.len()],
            _ => i32::from_le_bytes([self.byte(), self.byte(), self.byte(), self.byte()]),
        }
    }

    fn bytes(&mut self) -> Vec<u8> {
        let length = (usize::from(self.byte()) * usize::from(self.byte() % 16 + 1)).min(MAX_PAYLOAD);
        let piece = usize::from(self.byte() % 32) + 1;
        let (seed, rest) = self.0.split_at(piece.min(self.0.len()));
        self.0 = rest;
        if seed.is_empty() { vec![0; length] } else { seed.iter().copied().cycle().take(length).collect() }
    }
}

fn opening(context: ContextId) -> ContextOpen {
    ContextOpen {
        context,
        api: 3,
        renderer: Renderer::Teletext,
        level: Level::TwoFive,
        page: 0x100,
        subcode: 0,
        flags: ContextFlags::default(),
        tick_divisor: 1,
        language: "en".into(),
        channel_url: "https://example.test/chan/".into(),
        page_url: "https://example.test/chan/100.tti".into(),
        script_url: "https://example.test/chan/page.js".into(),
        channel_title: "Example".into(),
        seed: [0; 32],
        epoch_seconds: 1_800_000_000,
        zone_minutes: 0,
        keys: Vec::new(),
        sounds: vec![1, 2, 255],
        sound_files: Vec::new(),
        source_bytes: 10,
    }
}

fn context_of(byte: u8) -> ContextId {
    if byte & 1 == 0 { ContextId::Page } else { ContextId::Channel }
}

/// The local sounds the batches so far have started and not ended, by
/// local id: the audio channel, the family's code and its variant.
#[derive(Default)]
struct Playing(BTreeMap<u16, (u8, u8, u8)>);

impl Playing {
    /// Holds one batch's sound section to its bounds, and follows what it
    /// starts and ends.
    fn take(&mut self, operations: &[SoundOperation]) {
        let commands = operations.iter().filter(|operation| operation.is_command()).count();
        assert!(commands <= SOUND_COMMAND_BUDGET, "{commands} commands in one step");
        for operation in operations {
            match operation {
                SoundOperation::Play { channel, .. } | SoundOperation::Stop { channel, .. } => self.0.retain(|_, (on, _, _)| on != channel),
                SoundOperation::LocalStart { local, channel, code, variant, setup, at, .. } => {
                    assert!(*at <= MOST_AT, "a start {at} ahead");
                    assert!(setup.len() <= MOST_BLOCK_BYTES, "a setup block of {} bytes", setup.len());
                    assert!(check(setup).is_ok(), "a setup block the engine's reader refuses: {setup:?}");
                    for read in Events::new(setup) {
                        let Read::Event(event) = read else { panic!("a setup block holds what is no message: {read:?}") };
                        assert!(watch::accepts(*code, *variant, &event.message), "family {code} variant {variant} does not take {:?}", event.message);
                    }
                    // Any number of devices share a channel (DEC-7904 item 6).
                    assert!(*local != 0 && self.0.insert(*local, (*channel, *code, *variant)).is_none(), "local id {local} given twice");
                }
                SoundOperation::LocalStop { local, .. } => {
                    assert!(self.0.remove(local).is_some(), "a stop of local id {local}, which is not playing");
                }
                SoundOperation::Midi { local, status, data1, data2, at } => {
                    assert!(*at <= MOST_AT, "a message {at} ahead");
                    let message = if protocol::audio::is_real_time(*status) {
                        Message::RealTime(*status)
                    } else {
                        Message::Channel(ChannelMessage { status: *status, data1: *data1, data2: *data2 })
                    };
                    self.accepted(*local, &message);
                }
                SoundOperation::SystemExclusive { local, bytes, .. } => {
                    // A synth7 bank (gap M7) is held as the device's bank,
                    // not taken as a message.
                    let whole: Vec<u8> = core::iter::once(0xF0).chain(bytes.iter().copied()).collect();
                    let bank = self.0.get(local).is_some_and(|&(_, code, _)| watch::bank_message(code, &whole));
                    if !bank {
                        self.accepted(*local, &Message::SystemExclusive(bytes));
                    }
                }
                SoundOperation::Clear { local } => assert!(self.0.contains_key(local), "a clear of local id {local}, which is not playing"),
                SoundOperation::Watch { items, .. } => {
                    assert!(items.len() <= MAX_WATCH_ITEMS);
                    assert!(items.iter().filter(|item| is_metered(item)).count() <= MAX_WATCHED);
                }
                _ => {}
            }
        }
    }

    fn accepted(&self, local: u16, message: &Message<'_>) {
        let Some(&(_, code, variant)) = self.0.get(&local) else { panic!("a message to local id {local}, which is not playing: {message:?}") };
        assert!(watch::accepts(code, variant, message), "family {code} variant {variant} does not take {message:?}");
    }
}

/// Everything a refused call could have changed.
fn fingerprint(host: &mut Host) -> (usize, usize, String, String) {
    (host.state_bytes(), host.batch_bytes(), host.budget(ContextId::Page), host.budget(ContextId::Channel))
}

fuzz_target!(|data: &[u8]| {
    let mut input = Bytes(data);
    let mut host = Host::new();
    host.open(opening(ContextId::Channel), 10);
    host.open(opening(ContextId::Page), 10);
    let mut tick = 0_u64;
    host.begin_step(tick);
    host.begin_callback(ContextId::Page, Some(EventKind::TICK), 0);
    let mut playing = Playing::default();
    let mut sequence = 0_u32;
    for _ in 0..MAX_COMMANDS {
        if input.0.is_empty() {
            break;
        }
        match input.byte() % 12 {
            0 => {
                tick += u64::from(input.byte() % 70);
                if input.byte() % 8 == 0 {
                    // The tab is hidden: the held note offs leave.
                    host.sound_pausing();
                }
                host.begin_step(tick);
                host.begin_callback(context_of(input.byte()), Some(EventKind::TICK), 0);
            }
            1 => {
                sequence = sequence.wrapping_add(1);
                let batch = host.take_batch(sequence, &[]);
                playing.take(batch.sound.as_deref().unwrap_or_default());
                let mut written = Vec::new();
                if let Err(error) = write_to_decoder(&mut written, &FromScriptHost::Batch(Box::new(batch.clone()))) {
                    panic!("the batch is not a message the link takes: {error:?}\n{batch:#?}");
                }
                host.begin_callback(context_of(input.byte()), Some(EventKind::TIMER), 0);
            }
            2 => {
                let context = context_of(input.byte());
                host.close(context);
                host.open(opening(context), 10);
                host.begin_callback(context, Some(EventKind::TICK), 0);
            }
            3 => {
                // The decoder's word that an instrument process refused a
                // start, a queue or the budget, or a step of the render
                // budget's ladder (event 25).
                let what = [Refusal::Start, Refusal::Queue, Refusal::Budget, Refusal::Voices, Refusal::Ahead, Refusal::Stopped, Refusal::Restored]
                    [usize::from(input.byte() % 7)];
                let report = SoundReport::Refused { channel: input.byte() % 4, local: u16::from(input.byte() % 8), what };
                let _ = host.sound_reported(&report);
            }
            4 => {
                let values: Vec<i32> = (0..input.byte() % 4).map(|_| input.int()).collect();
                host.audio_values(context_of(input.byte()), &values);
            }
            _ => {
                let context = match input.byte() % 16 {
                    0 => 0,
                    1 => 3,
                    other => i32::from(other % 2) + 1,
                };
                let op = OPERATIONS[usize::from(input.byte()) % OPERATIONS.len()].number();
                let count = usize::from(input.byte() % 10);
                let ints: Vec<i32> = (0..count).map(|_| input.int()).collect();
                let bytes = input.bytes();
                let payload = match input.byte() % 4 {
                    0 => Payload::None,
                    1 | 2 => Payload::Bytes(&bytes),
                    _ => Payload::Ints(&bytes),
                };
                let before = fingerprint(&mut host);
                let reply = host.call(context, op, &ints, payload);
                if matches!(reply, Reply::Range(_) | Reply::Type(_) | Reply::Error(_)) {
                    assert_eq!(fingerprint(&mut host), before, "a refused call changed the host: {reply:?}");
                }
            }
        }
    }
});
