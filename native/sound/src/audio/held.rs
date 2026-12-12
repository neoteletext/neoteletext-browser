//! What one channel's mixer holds of samples, against what the sound
//! helper may hold (REQ-5524: `protocol::audio::MAX_HELD_SAMPLES` for one
//! channel, and for all the total the trusted core sized from the
//! machine's memory and told it, `ToSound::TotalHeld`; DEC-7904 item 14,
//! TODO-7650 B5). The trusted
//! core's ledger charges what a decoder names, and releases a sound as
//! soon as it is forgotten; but the mixer keeps a forgotten sound while a
//! voice plays it out, so a decoder that forgot sounds it had looped or
//! queued could make the helper hold beyond the ledger. This count is of
//! what the mixer holds.
//!
//! Every buffer the mixer is given under a name is counted until the name
//! is let go. A buffer let go of is freed by the mixer once no voice plays
//! it, which the mixer does not tell: a voice's sound, the one it fades
//! out and the one it queues may each still be one let go of. So a buffer
//! let go of that was ever started stays counted until the mixer is next
//! seen to play nothing at a point where it frees what it let go of (each
//! definition, live or local sound, and forgetting). Since at most
//! [`RETAINED`] of them are held at once, only the largest that many are
//! counted: a bound on what the voices hold, never less.

use std::collections::{BTreeMap, BTreeSet};

use neoteletext_audio_mix::SoundKey;
use protocol::audio::{HIGHEST_RATE_HZ, MAX_HELD_SAMPLES};

use super::local::VOICES;
use super::resample::MIX_RATE_HZ;

// The protocol's bounds in seconds of sound (`MAX_LOADED_SOUND_SECONDS`)
// count at the highest rate a sound has, which is the mix's.
const _: () = assert!(HIGHEST_RATE_HZ == MIX_RATE_HZ);

/// The buffers let go of that the mixer may still hold: each voice's
/// sound, the one it fades out and the one queued after it
/// (`neoteletext_audio_mix::Mixer`'s voices).
const RETAINED: usize = 3 * VOICES;

/// One channel's count.
#[derive(Debug, Default)]
pub(super) struct Held {
    /// The samples of each buffer under a name still held, by its key.
    named: BTreeMap<SoundKey, usize>,
    /// Their sum.
    named_samples: usize,
    /// The keys started since the mixer last played nothing, of the names
    /// still held: a buffer never started is freed as soon as it is let
    /// go of.
    started: BTreeSet<SoundKey>,
    /// The samples of the largest [`RETAINED`] buffers let go of after
    /// being started, since the mixer last played nothing.
    retiring: Vec<usize>,
}

impl Held {
    /// The samples counted.
    pub(super) fn samples(&self) -> usize {
        self.named_samples.saturating_add(self.retiring.iter().sum())
    }

    /// Whether a buffer of `samples` may be given under a name, in place of
    /// the one of `replaced` samples that name's key holds, while what the
    /// other channels hold leaves this one `held_room` of the total.
    pub(super) fn has_room(&self, samples: usize, replaced: usize, held_room: u64) -> bool {
        let held = u64::try_from(self.samples().saturating_sub(replaced).saturating_add(samples)).unwrap_or(u64::MAX);
        held <= MAX_HELD_SAMPLES && held <= held_room
    }

    /// The samples the buffer under `key` holds.
    pub(super) fn of(&self, key: SoundKey) -> usize {
        self.named.get(&key).copied().unwrap_or(0)
    }

    /// A buffer of `samples` was given under `key`, in place of what the
    /// key held: the mixer frees the old buffer of a key at once.
    pub(super) fn given(&mut self, key: SoundKey, samples: usize) {
        let old = self.named.insert(key, samples).unwrap_or(0);
        self.named_samples = self.named_samples.saturating_sub(old).saturating_add(samples);
    }

    /// A voice was started on `key`.
    pub(super) fn started(&mut self, key: SoundKey) {
        if self.named.contains_key(&key) {
            self.started.insert(key);
        }
    }

    /// The name of `key` was let go of, and the mixer told to forget it.
    pub(super) fn let_go(&mut self, key: SoundKey) {
        let Some(samples) = self.named.remove(&key) else { return };
        self.named_samples = self.named_samples.saturating_sub(samples);
        if self.started.remove(&key) {
            self.retiring.push(samples);
            self.retiring.sort_unstable_by(|a, b| b.cmp(a));
            self.retiring.truncate(RETAINED);
        }
    }

    /// The mixer freed what it let go of with no voice playing: nothing
    /// let go of is held any more, and nothing named was started since.
    pub(super) fn settled(&mut self) {
        self.retiring.clear();
        self.started.clear();
    }
}
