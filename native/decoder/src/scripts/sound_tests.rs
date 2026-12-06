//! The scripts' sound keeper's tests: loads through the keeper as the
//! script host's batch and the fetcher's answers drive it.
#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::arithmetic_side_effects, clippy::panic, reason = "tests")]

use neoteletext_audio::encode::{Sound as Writer, sound_file};
use protocol::audio::{Audio, MAX_SOUND_SAMPLES, Sound};
use protocol::script::sound::{MAX_SOUND_PIECE_BYTES, SoundPiece};

use super::*;
use crate::engine::tests::{OPUS_FRAME_SAMPLES, OPUS_PACKET, opus_frames};

/// The page the loads are made for.
const PAGE: u16 = 0x100;
/// Opus frames a second: 20 ms each (decision E.124).
const FRAMES_PER_SECOND: usize = 50;

/// A sound file of one stored Opus sound labelled `label`, of `frames`
/// 20 ms frames.
fn file_of(label: &str, frames: usize) -> Vec<u8> {
    let samples = u32::try_from(frames * OPUS_FRAME_SAMPLES).unwrap();
    let mut sound = Writer::opus(1, 1, OPUS_PACKET, &opus_frames(frames), samples).unwrap();
    sound.label = Some(label.as_bytes().to_vec());
    sound_file(&[sound]).unwrap()
}

/// Loads `file` as load `load` of the page context, as the batch asks and
/// the fetcher answers in pieces: what the load came to. The voice
/// operations the ask itself made are taken first, so that what the
/// engine holds after is the load's own.
fn load(keeper: &mut Keeper, engine: &mut Engine, load: u16, file: &[u8]) -> LoadOutcome {
    let name = SoundName::parse(b"tune.ttau").unwrap();
    let mut out = Vec::new();
    keeper.operations(&[SoundOperation::Load { context: ContextId::Page, load, name }], &|_, _| true, &|_| false, PAGE, engine, &mut out).unwrap();
    engine.take_sounds();
    let total = u32::try_from(file.len()).unwrap();
    for (index, piece) in file.chunks(MAX_SOUND_PIECE_BYTES).enumerate() {
        let offset = u32::try_from(index * MAX_SOUND_PIECE_BYTES).unwrap();
        keeper.answered(SoundAnswer::Piece(SoundPiece { load, total, offset, bytes: piece.to_vec() }), engine, &mut out).unwrap();
    }
    let reports = keeper.take_reports(usize::MAX);
    match reports.as_slice() {
        [SoundReport::Loaded { load: reported, outcome }] if *reported == load => outcome.clone(),
        other => panic!("one report of the load, not {other:?}"),
    }
}

/// Whether the receiver holds a sound under the handle and generation the
/// keeper's last load was given, had it held one: a play of it is tried,
/// as a rule's command, and the voice operations it makes are looked at.
/// A stored sound reaches the sound helper only when it is to play, so
/// the receiver is asked this way.
fn last_load_held(keeper: &Keeper, engine: &mut Engine) -> bool {
    const VOICE: u8 = 0;
    let handle = SCRIPT_SOUND_HANDLES.clone().find(|handle| !keeper.generations.contains_key(handle)).unwrap();
    engine.take_sounds();
    engine.script_control(VOICE, ControlOperation::Play, handle, keeper.generation, 100, 0, Some(PAGE));
    let held = engine.take_sounds().iter().any(|audio| matches!(audio, Audio::Start { sound, .. } if sound.handle == handle));
    engine.script_control(VOICE, ControlOperation::Stop, 0, 0, 0, 0, None);
    engine.take_sounds();
    held
}

/// A script's sound file is refused whole, by the bound's name, before
/// any of it reaches the receiver: one sound longer than the browser
/// plays (`MAX_SOUND_SAMPLES`), and a file that would take the scripts'
/// loads past `MAX_LOADED_SOUND_SECONDS`. Before, the first loaded,
/// though the sound helper is never given a sound so long; and the second
/// was pushed into the receiver first and refused after, so the receiver
/// held sounds under handles the keeper counted free (TODO-7650 B5).
#[test]
fn a_load_past_a_bound_is_refused_before_the_receiver_holds_any_of_it() {
    let mut engine = Engine::new();
    engine.open_page(Some(PAGE));
    let mut keeper = Keeper::default();

    let frames = usize::try_from(MAX_SOUND_SAMPLES).unwrap() / OPUS_FRAME_SAMPLES + 1;
    assert_eq!(load(&mut keeper, &mut engine, 1, &file_of("long", frames)), LoadOutcome::Bound(String::from("MAX_SOUND_SAMPLES")));
    assert!(!last_load_held(&keeper, &mut engine), "nothing of the refused file reached the receiver");

    // Two files of 100 seconds: the second would hold 200 of the 180.
    let hundred_seconds = 100 * FRAMES_PER_SECOND;
    assert!(u64::from(MAX_LOADED_SOUND_SECONDS) < 2 * 100);
    assert!(matches!(load(&mut keeper, &mut engine, 2, &file_of("first", hundred_seconds)), LoadOutcome::Loaded(_)));
    assert_eq!(load(&mut keeper, &mut engine, 3, &file_of("second", hundred_seconds)), LoadOutcome::Bound(String::from("MAX_LOADED_SOUND_SECONDS")));
    assert!(!last_load_held(&keeper, &mut engine), "nothing of the second file reached the receiver");
}

/// A script's play uses the generation its handle was loaded with (design
/// section 1.5 fault 3, DEC-7872 item 6). The first load is generation 1,
/// as every play once was, so the second load's sound, generation 2, is
/// the one a play of generation 1 never started.
#[test]
fn a_script_plays_a_loaded_sound_at_the_generation_it_was_loaded_with() {
    const VOICE: u8 = 1;
    let mut engine = Engine::new();
    engine.open_page(Some(PAGE));
    let mut keeper = Keeper::default();
    let LoadOutcome::Loaded(first) = load(&mut keeper, &mut engine, 1, &file_of("first", 10)) else { panic!("the first file loads") };
    let LoadOutcome::Loaded(second) = load(&mut keeper, &mut engine, 2, &file_of("second", 10)) else { panic!("the second file loads") };
    engine.take_sounds();
    let (first, second) = (first[0].handle, second[0].handle);
    assert_ne!(first, second);
    assert_eq!((keeper.generation_of(first), keeper.generation_of(second)), (1, 2));

    engine.script_sound(
        PAGE,
        &[SoundOperation::Play {
            context: ContextId::Page,
            channel: VOICE,
            sound: second,
            gain: 100,
            flags: 0,
            fade_ms: neoteletext_audio::MIN_FADE_MS,
            duck: 0,
            local: 0,
            at: 0,
        }],
        &|handle| keeper.generation_of(handle),
    );
    let sound = Sound { handle: second, generation: 2 };
    let sounds = engine.take_sounds();
    assert!(sounds.iter().any(|audio| matches!(audio, Audio::Start { channel: VOICE, sound: started, .. } if *started == sound)), "{sounds:?}");
}
