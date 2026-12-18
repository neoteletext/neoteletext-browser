//! The batch's section SOUND as the decoder carries it out (the script
//! API's specification section 11.4, target 30; TODO-7831): the script
//! host is untrusted, so its sound operations are arbitrary, written as a
//! compromised script host could write them and read by the link's own
//! reader (`read_to_decoder`), then given to the decoder's
//! `Engine::script_sound` for an open page. Whatever they are, nothing
//! panics; a step carries no more commands than `SOUND_COMMAND_BUDGET`
//! and no list of watched values past `MOST_WATCHED_VALUES`; every voice operation the
//! decoder makes is one the trusted core's reader takes; and a message to
//! a local id no start of this input gave sends nothing (the departure
//! recorded for TODO-7831: a foreign or stale local id is dropped, not an
//! end of the link, since a stale one is a race and not a fault).
//!
//! Not reached here: the merge of the scripts' watch slots with a rule
//! table's, which needs a page with a rule table open; the decoder's unit
//! tests hold it.
#![no_main]

use std::cell::RefCell;
use std::collections::BTreeSet;

use decoder::Engine;
use libfuzzer_sys::fuzz_target;
use neoteletext_core::types::SoundName;
use protocol::audio::Audio;
use protocol::decoder::{FromDecoder, read_from_decoder, write_to_core};
use protocol::rules::SOUND_COMMAND_BUDGET;
use protocol::script::batch::{SOUND_COMMANDS, SoundOperation, WatchItem, WatchTarget};
use protocol::script::sound::StreamControl;
use protocol::audio::SPECTRUM_BANDS;
use protocol::script::{Batch, ContextId, FromScriptHost, MAX_WATCH_ITEMS, MAX_WATCHED, read_to_decoder, write_to_decoder};

/// The most values a context's list of watched values holds, as
/// `Engine::script_audio_values` makes it: at most `MAX_WATCHED` watches,
/// each one value, or ten for a channel's `"bands"` (DEC-8300 item 7).
const MOST_WATCHED_VALUES: usize = MAX_WATCHED * SPECTRUM_BANDS;
// The list always fits the message that carries it.
const _: () = assert!(MOST_WATCHED_VALUES <= MAX_WATCH_ITEMS);

thread_local! {
    // One engine for the whole run, as the `engine` target keeps: its page
    // store is leaked, one per process by design, so it is made before the
    // first input and never dropped.
    static ENGINE: &'static RefCell<Engine> = Box::leak(Box::new(RefCell::new(Engine::new())));
}

/// The open page the operations are for.
const PAGE: u16 = 0x100;
/// The most batches one input gives, and the most operations one batch.
const MAX_BATCHES: usize = 16;
const MAX_OPERATIONS: usize = 64;
/// The longest setup block or system exclusive message one operation
/// gives: past both bounds, so that the writer's checks are reached.
const MAX_PAYLOAD: usize = 1200;

const _: () = assert!(SOUND_COMMANDS == SOUND_COMMAND_BUDGET as usize, "the reader's bound is the trusted core's budget");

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

    fn bytes(&mut self) -> Vec<u8> {
        let length = (usize::from(self.byte()) * usize::from(self.byte() % 8 + 1)).min(MAX_PAYLOAD);
        let piece = usize::from(self.byte() % 32) + 1;
        let (seed, rest) = self.0.split_at(piece.min(self.0.len()));
        self.0 = rest;
        if seed.is_empty() { vec![0xF7; length] } else { seed.iter().copied().cycle().take(length).collect() }
    }

    fn context(&mut self) -> ContextId {
        if self.byte() & 1 == 0 { ContextId::Page } else { ContextId::Channel }
    }

    /// A local id: most often one of a few small ones, so that starts and
    /// messages meet.
    fn local(&mut self) -> u16 {
        if self.byte() < 224 { u16::from(self.byte() % 8) } else { self.u16() }
    }

    fn operation(&mut self) -> SoundOperation {
        match self.byte() % 13 {
            0 => SoundOperation::Play {
                context: self.context(),
                channel: self.byte(),
                sound: self.byte(),
                gain: self.byte(),
                flags: self.byte(),
                fade_ms: self.u16(),
                duck: self.byte(),
                local: self.local(),
                at: self.u16(),
            },
            1 => SoundOperation::Stop { channel: self.byte(), fade_ms: self.u16(), at: self.u16() },
            2 => SoundOperation::Gain { channel: self.byte(), gain: self.byte(), fade_ms: self.u16(), at: self.u16() },
            3 | 4 => SoundOperation::LocalStart {
                context: self.context(),
                local: self.local(),
                channel: self.byte() % 5,
                code: self.byte() % 26,
                variant: self.byte() % 4,
                gain: self.byte(),
                fade_ms: self.u16(),
                duck: self.byte() % 8,
                option: self.byte() % 4,
                split: self.byte(),
                setup: if self.byte() & 1 == 0 { Vec::new() } else { self.bytes() },
                at: self.u16(),
            },
            5..=7 => SoundOperation::Midi { local: self.local(), status: self.byte(), data1: self.byte(), data2: self.byte(), at: self.u16() },
            8 => SoundOperation::SystemExclusive { local: self.local(), bytes: self.bytes(), at: self.u16() },
            9 => SoundOperation::LocalStop { local: self.local(), fade_ms: self.u16(), at: self.u16() },
            11 => SoundOperation::Clear { local: self.local() },
            10 => {
                let context = self.context();
                let items = (0..self.byte() % 40)
                    .map(|_| WatchItem {
                        target: if self.byte() & 1 == 0 { WatchTarget::Channel(self.byte()) } else { WatchTarget::Local(self.local()) },
                        space: self.byte() % 8,
                        b: self.u16(),
                        c: self.u16(),
                        d: self.u16(),
                    })
                    .collect();
                SoundOperation::Watch { context, items }
            }
            _ => match self.byte() % 3 {
                0 => SoundOperation::Release { load: self.u16() },
                1 => SoundOperation::StreamControl { stream: self.byte(), control: StreamControl::Stop, value: 0 },
                _ => SoundOperation::Load { context: self.context(), load: self.u16(), name: SoundName::parse(b"tune.ttau").expect("a sound file's name") },
            },
        }
    }
}

/// What the link carries of `operations`, read back by its own reader:
/// `None` when its writer refuses them, as the script host's would.
fn carried(operations: Vec<SoundOperation>) -> Option<Vec<SoundOperation>> {
    let batch = Batch { sound: Some(operations), ..Batch::default() };
    let mut written = Vec::new();
    write_to_decoder(&mut written, &FromScriptHost::Batch(Box::new(batch))).ok()?;
    match read_to_decoder(&mut written.as_slice()) {
        Ok(Some(FromScriptHost::Batch(batch))) => batch.sound,
        other => panic!("what the writer wrote is not read back: {other:?}"),
    }
}

/// Holds what the decoder made to the trusted core's reader, and gives how
/// many of its operations act on a sound: the step's anchor, which goes
/// before any timed operation whether or not that operation is then
/// dropped, acts on none (script-api.md section 3.5.3).
fn told(engine: &mut Engine) -> usize {
    let sounds = engine.take_sounds();
    for audio in &sounds {
        let message = FromDecoder::Audio(audio.clone());
        let mut written = Vec::new();
        assert!(write_to_core(&mut written, &message).is_ok(), "the trusted core's reader refuses {audio:?}");
        assert_eq!(read_from_decoder(&mut written.as_slice()).ok().flatten().as_ref(), Some(&message));
    }
    sounds.iter().filter(|audio| !matches!(audio, Audio::Anchor)).count()
}

fuzz_target!(init: { ENGINE.with(|_| ()); }, |data: &[u8]| {
    let mut input = Bytes(data);
    ENGINE.with(|engine| {
        let mut held = engine.borrow_mut();
        let engine = &mut *held;
        // Each input begins as the scripts' first step does.
        engine.script_sound_stopped();
        let _ = engine.take_sounds();
        let mut started: BTreeSet<u16> = BTreeSet::new();
        for _ in 0..MAX_BATCHES {
            if input.0.is_empty() {
                break;
            }
            let count = usize::from(input.byte()) % MAX_OPERATIONS;
            let operations: Vec<SoundOperation> = (0..count).map(|_| input.operation()).collect();
            let Some(operations) = carried(operations) else { continue };
            assert!(operations.iter().filter(|operation| operation.is_command()).count() <= SOUND_COMMANDS);
            for operation in &operations {
                engine.script_sound(PAGE, core::slice::from_ref(operation), &|_| 0);
                let made = told(engine);
                match operation {
                    SoundOperation::LocalStart { local, .. } => {
                        started.insert(*local);
                    }
                    SoundOperation::Midi { local, .. }
                    | SoundOperation::SystemExclusive { local, .. }
                    | SoundOperation::LocalStop { local, .. }
                    | SoundOperation::Clear { local } => {
                        assert!(made == 0 || started.contains(local), "a message to local id {local}, which no start gave, sent {made}");
                    }
                    _ => {}
                }
            }
            for context in [ContextId::Page, ContextId::Channel] {
                if let Some(values) = engine.script_audio_values(context) {
                    assert!(values.values.len() <= MOST_WATCHED_VALUES);
                }
            }
            let _ = engine.script_sound_state().take_refusals(usize::MAX);
        }
    });
});
