//! Page 800, a synthesizer the page's own rule table plays in the browser
//! (neoteletext-common's page-rules.md RULE-62, RULE-64 and RULE-65): the
//! key A plays middle C on a local sound of synth7 for as long as it is
//! held, and the table reports to the channel when the sound's metered
//! level first reaches a meter's lowest segment. No key goes to the
//! channel: the browser alone plays the note. It is the page the
//! browser's timed test between its real processes opens
//! (`core/tests/timed_processes.rs`, RULE-66).

use neoteletext_audio::Codec;
use neoteletext_audio::encode::{Command, Sound, packets};
use neoteletext_audio_instruments::synth7;
use neoteletext_rules::command::{self, Command as RuleCommand, TYPE_LOCAL_MIDI, TYPE_REPORT};
use neoteletext_rules::table::{Framed, Key, KeyKind, KeyMatch, Node, Operator, Rule, SOUND_LEVEL, Table, Trigger, Value};

use super::sounds::{AUDIO_SERVICE, BELL_HANDLE};
use super::tti::{ALPHA_CYAN, ALPHA_WHITE, ALPHA_YELLOW, Page, Row};

/// The page.
pub(super) const PAGE: u16 = 0x800;
/// The audio channel the local sound plays on: the first of the effects'
/// channels, which nothing else plays on while this page is open.
const VOICE: u8 = 0;
/// The key that plays the note, and the note: middle C at full velocity.
const KEY: char = 'a';
const NOTE: u8 = 60;
const VELOCITY: u8 = 127;
/// MIDI's note-on and note-off on the first MIDI channel.
const NOTE_ON: u8 = 0x90;
const NOTE_OFF: u8 = 0x80;
/// The level at which a meter's lowest segment lights (RULE-93: −36
/// decibels).
const LEVEL: i32 = 4;
/// The handles the bank and the local sound take, after the channel's
/// other sounds.
const BANK_HANDLE: u8 = BELL_HANDLE + 1;
const LOCAL_HANDLE: u8 = BELL_HANDLE + 2;
/// Every sound of the page is its first generation.
const GENERATION: u16 = 1;
/// The local sound's play: the operation that starts a sound, its gain and
/// its fade, as the piano's notes are played.
const PLAY: u8 = 1;
const GAIN: u8 = 100;
const FADE_MS: u16 = 5;

/// Fills `table` with the page's rules: A down plays the note, A up ends
/// it, and the level reaching [`LEVEL`] is reported; `None` when a group
/// does not fit, which a table of three small groups never does.
pub(super) fn fill(table: &mut Table, subcode: u16) -> Option<()> {
    let mut group = |kind: u8, made: &RuleCommand| {
        let mut body = [0_u8; neoteletext_rules::limits::MAX_COMMAND_BYTES];
        let length = command::encode(made, PAGE, subcode, &mut body).ok()?;
        table.push_group(&[Framed { kind, body: body.get(..length)?, bindings: &[] }]).ok()
    };
    let note = |status, data2| RuleCommand::LocalMidi { channel: VOICE, status, data1: NOTE, data2 };
    let on = group(TYPE_LOCAL_MIDI, &note(NOTE_ON, VELOCITY))?;
    let off = group(TYPE_LOCAL_MIDI, &note(NOTE_OFF, 0))?;
    let report = group(TYPE_REPORT, &RuleCommand::Report { value: None })?;
    let keys = KeyMatch::of(&[Key::of(KeyKind::Character, u32::from(KEY))]);
    let down = Rule::new(Trigger::Key { keys, repeat: false }, on);
    let up = Rule::new(Trigger::KeyUp { keys }, off);
    let mut lit = Rule::new(Trigger::Becomes, report);
    lit.condition = neoteletext_rules::table::condition(&[Node::compare(Value::sound(VOICE, SOUND_LEVEL), Operator::GreaterOrEqual, LEVEL)]);
    for rule in [down, up, lit] {
        table.rules.push(rule).ok()?;
    }
    Some(())
}

/// The local sound, as packets: synth7's bank of its plain voice, the
/// local sound that uses it, and its play on [`VOICE`] for this page, with
/// the audio channel's next sequence number; `None` if any record cannot
/// be made.
pub(super) fn local_sound(record_id: u8, sequence: u16) -> Option<(Vec<u8>, u8)> {
    // synth7's bank is its 32-voice bulk dump.
    let voices = [synth7::Patch::DEFAULT; synth7::patch::BANK_VOICES];
    let bank = Sound::bank(BANK_HANDLE, GENERATION, Codec::Synth7, &synth7::sysex::bank_dump(&voices)).ok()?;
    let mut local = Sound::local(LOCAL_HANDLE, GENERATION, Codec::Synth7, &[]).ok()?;
    local.banks = vec![BANK_HANDLE];
    let play = Command {
        channel: VOICE,
        sequence,
        operation: PLAY,
        handle: LOCAL_HANDLE,
        generation: GENERATION,
        gain: GAIN,
        fade_ms: FADE_MS,
        flags: 0,
        duck: 0,
        page: Some(PAGE),
        music: None,
    };
    let mut records = vec![bank.object_record().ok()?];
    records.extend(bank.data_records());
    records.push(local.object_record().ok()?);
    records.extend(local.data_records());
    records.push(play.record());
    let (packets, next) = packets(AUDIO_SERVICE, record_id, &records);
    Some((packets.iter().flat_map(|packet| packet.bytes).collect(), next))
}

/// The audio channel the local sound plays on, for its sequence numbers.
pub(super) const fn voice() -> usize {
    VOICE as usize
}

/// The page as drawn.
pub(super) fn page() -> Page {
    let mut page = Page::new(PAGE, "Synthesizer");
    page.row(3, Row::new().code(ALPHA_WHITE).text("Hold A: middle C on synth7, played by"));
    page.row(4, Row::new().code(ALPHA_WHITE).text("this page's own rules in the browser."));
    page.row(6, Row::new().code(ALPHA_YELLOW).text("No key goes to the channel."));
    page.row(8, Row::new().code(ALPHA_CYAN).text("The browser's timed test plays it."));
    page
}
