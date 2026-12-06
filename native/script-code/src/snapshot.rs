//! The snapshot a container's first context starts from (DESIGN.md
//! section 4.4 item 4; DEC-7699 item 8, TODO-7704 step 3): the module's
//! linear memory after QuickJS started, one context was made and the
//! browser's own prelude ran in it, and that context was set aside
//! unnumbered (`nt_context_set_aside` in `qjs/shim.c`). The build script
//! makes it by running the module as the container would, before any page
//! exists, and this crate embeds it beside the image. A container restores
//! it over a fresh instance's memory, then gives the context its number
//! and a fresh `Math.random` seed (`nt_context_adopt`), so that starting a
//! container costs a copy rather than the prelude's run.
//!
//! The format, all numbers 32-bit little-endian: the memory's size in
//! bytes after the prelude ran, then runs, each an offset, a length and
//! that many bytes, in rising order and apart. A run is where the memory
//! differs from a fresh instance's, the module's own data segments, so
//! that the fresh memory with the runs written over it is the memory the
//! prelude left. The build script includes this file by path.

/// The bytes of each number in the format.
const WORD_BYTES: usize = 4;

/// The most bytes two runs may be apart before they are joined into one,
/// so that a few equal bytes between differences do not each cost a run's
/// eight bytes of offset and length.
#[cfg_attr(not(test), allow(dead_code, reason = "the build script's half: the program only reads a snapshot"))]
const JOIN_GAP_BYTES: usize = 32;

/// The snapshot of `after`, a memory that started as `before` (shorter or
/// as long: what lies past `before` started as zeros). None when a number
/// would not fit in 32 bits.
#[must_use]
#[cfg_attr(not(test), allow(dead_code, reason = "the build script's half: the program only reads a snapshot"))]
pub fn encode(before: &[u8], after: &[u8]) -> Option<Vec<u8>> {
    let differs = |at: usize| after.get(at) != Some(before.get(at).unwrap_or(&0));
    let mut out = Vec::new();
    out.extend_from_slice(&u32::try_from(after.len()).ok()?.to_le_bytes());
    let mut at = 0;
    while at < after.len() {
        if !differs(at) {
            at += 1;
            continue;
        }
        let start = at;
        let mut end = at + 1;
        at += 1;
        while at < after.len() && at - end < JOIN_GAP_BYTES {
            if differs(at) {
                end = at + 1;
            }
            at += 1;
        }
        out.extend_from_slice(&u32::try_from(start).ok()?.to_le_bytes());
        out.extend_from_slice(&u32::try_from(end - start).ok()?.to_le_bytes());
        out.extend_from_slice(after.get(start..end)?);
    }
    Some(out)
}

/// A snapshot read back and found whole.
#[derive(Debug, Clone, Copy)]
pub struct Snapshot<'a> {
    /// The memory's size in bytes after the prelude ran.
    pub memory_bytes: usize,
    /// The runs, as they are written.
    runs: &'a [u8],
}

/// The number at `at` in `bytes`.
fn word(bytes: &[u8], at: usize) -> Option<usize> {
    let word: [u8; WORD_BYTES] = bytes.get(at..at.checked_add(WORD_BYTES)?)?.try_into().ok()?;
    usize::try_from(u32::from_le_bytes(word)).ok()
}

/// The run at `at` in `runs`: its offset, its bytes, and where the next
/// starts.
fn run_at(runs: &[u8], at: usize) -> Option<(usize, &[u8], usize)> {
    let offset = word(runs, at)?;
    let length = word(runs, at.checked_add(WORD_BYTES)?)?;
    let start = at.checked_add(2 * WORD_BYTES)?;
    let end = start.checked_add(length)?;
    Some((offset, runs.get(start..end)?, end))
}

/// `bytes` read as a snapshot: none unless every run lies inside the
/// memory, in rising order and apart, and nothing follows the last.
#[must_use]
pub fn decode(bytes: &[u8]) -> Option<Snapshot<'_>> {
    let memory_bytes = word(bytes, 0)?;
    let runs = bytes.get(WORD_BYTES..)?;
    let mut at = 0;
    let mut free_from = 0;
    while at < runs.len() {
        let (offset, data, next) = run_at(runs, at)?;
        if offset < free_from || offset.checked_add(data.len())? > memory_bytes {
            return None;
        }
        free_from = offset + data.len();
        at = next;
    }
    Some(Snapshot { memory_bytes, runs })
}

impl<'a> Snapshot<'a> {
    /// Each run: where it goes in the memory, and its bytes.
    pub fn runs(&self) -> impl Iterator<Item = (usize, &'a [u8])> + 'a {
        let runs = self.runs;
        let mut at = 0;
        core::iter::from_fn(move || {
            let (offset, data, next) = run_at(runs, at)?;
            at = next;
            Some((offset, data))
        })
    }

    /// The bytes the runs hold in all.
    #[must_use]
    pub fn data_bytes(&self) -> usize {
        self.runs().map(|(_, data)| data.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::{decode, encode};

    #[test]
    fn a_snapshot_written_over_the_fresh_memory_gives_the_memory_after() {
        let before = [0, 1, 2, 3, 0, 0, 0, 9];
        let mut after = vec![0_u8; 200];
        after[1] = 1;
        after[2] = 7;
        after[7] = 0;
        after[150] = 5;
        let bytes = encode(&before, &after).unwrap();
        let snapshot = decode(&bytes).unwrap();
        assert_eq!(snapshot.memory_bytes, after.len());
        let mut restored = before.to_vec();
        restored.resize(snapshot.memory_bytes, 0);
        for (offset, data) in snapshot.runs() {
            restored[offset..offset + data.len()].copy_from_slice(data);
        }
        assert_eq!(restored, after);
    }

    #[test]
    fn a_snapshot_with_a_run_outside_its_memory_or_out_of_order_is_refused() {
        let mut outside = 8_u32.to_le_bytes().to_vec();
        outside.extend_from_slice(&6_u32.to_le_bytes());
        outside.extend_from_slice(&4_u32.to_le_bytes());
        outside.extend_from_slice(&[1, 2, 3, 4]);
        assert!(decode(&outside).is_none());
        let mut backwards = 16_u32.to_le_bytes().to_vec();
        for offset in [8_u32, 0] {
            backwards.extend_from_slice(&offset.to_le_bytes());
            backwards.extend_from_slice(&1_u32.to_le_bytes());
            backwards.push(1);
        }
        assert!(decode(&backwards).is_none());
        let mut cut = 16_u32.to_le_bytes().to_vec();
        cut.extend_from_slice(&0_u32.to_le_bytes());
        cut.extend_from_slice(&4_u32.to_le_bytes());
        cut.push(1);
        assert!(decode(&cut).is_none());
    }
}
