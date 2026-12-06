//! The snapshot's format. The build script of `neoteletext-script-code`
//! includes this file by path to write a snapshot; the program reads one.
//!
//! All numbers are 32-bit little-endian. First the identity: the SHA-256
//! of everything after it, written by the build, read by nobody but the
//! check that a shared image and the program's own snapshot are one
//! ([`Snapshot::identity_hex`]). Then the memory's size in bytes after
//! the prelude ran. Then runs, each an offset, a length and that many
//! bytes, in rising order and apart. A run is where the memory differs
//! from zeros, so that a memory of zeros with the runs written over it is
//! the memory the prelude left: a fresh instance's memory, whose own data
//! segments the runs hold again, or a new file of that size (a shared
//! image, made by a process that has no WebAssembly runtime).

/// The bytes of each number in the format.
const WORD_BYTES: usize = 4;

/// The bytes of the identity: a SHA-256.
pub const IDENTITY_BYTES: usize = 32;

/// The most bytes two runs may be apart before they are joined into one,
/// so that a few equal bytes between differences do not each cost a run's
/// eight bytes of offset and length.
#[cfg_attr(not(test), allow(dead_code, reason = "the build script's half: the program only reads a snapshot"))]
const JOIN_GAP_BYTES: usize = 32;

/// The snapshot of `after`, a memory that started as zeros, its identity
/// made by `digest` (SHA-256) from what follows it. None when a number
/// would not fit in 32 bits.
#[must_use]
#[cfg_attr(not(test), allow(dead_code, reason = "the build script's half: the program only reads a snapshot"))]
pub fn encode(after: &[u8], digest: impl FnOnce(&[u8]) -> [u8; IDENTITY_BYTES]) -> Option<Vec<u8>> {
    let differs = |at: usize| after.get(at).is_some_and(|byte| *byte != 0);
    let mut body = Vec::new();
    body.extend_from_slice(&u32::try_from(after.len()).ok()?.to_le_bytes());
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
        body.extend_from_slice(&u32::try_from(start).ok()?.to_le_bytes());
        body.extend_from_slice(&u32::try_from(end - start).ok()?.to_le_bytes());
        body.extend_from_slice(after.get(start..end)?);
    }
    let mut out = digest(&body).to_vec();
    out.extend_from_slice(&body);
    Some(out)
}

/// A snapshot read back and found whole.
#[derive(Debug, Clone, Copy)]
pub struct Snapshot<'a> {
    /// The SHA-256 of the rest, as the build wrote it.
    identity: &'a [u8],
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
    let identity = bytes.get(..IDENTITY_BYTES)?;
    let body = bytes.get(IDENTITY_BYTES..)?;
    let memory_bytes = word(body, 0)?;
    let runs = body.get(WORD_BYTES..)?;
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
    Some(Snapshot { identity, memory_bytes, runs })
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

    /// The identity as lowercase hexadecimal: what a shared image made
    /// from this snapshot is named by, so that a program refuses an image
    /// made from another build's (`confine::SharedImage`).
    #[must_use]
    pub fn identity_hex(&self) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut text = String::with_capacity(2 * IDENTITY_BYTES);
        for byte in self.identity {
            for nibble in [byte >> 4, byte & 0x0f] {
                text.push(char::from(DIGITS[usize::from(nibble)]));
            }
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::{IDENTITY_BYTES, decode, encode};

    /// A stand-in digest: the tests check the format, not SHA-256.
    fn digest(body: &[u8]) -> [u8; IDENTITY_BYTES] {
        let mut out = [0; IDENTITY_BYTES];
        out[0] = u8::try_from(body.len() % 256).unwrap();
        out
    }

    #[test]
    fn a_snapshot_written_over_zeros_gives_the_memory_after() {
        let mut after = vec![0_u8; 200];
        after[1] = 1;
        after[2] = 7;
        after[150] = 5;
        let bytes = encode(&after, digest).unwrap();
        let snapshot = decode(&bytes).unwrap();
        assert_eq!(snapshot.memory_bytes, after.len());
        let mut restored = vec![0_u8; snapshot.memory_bytes];
        for (offset, data) in snapshot.runs() {
            restored[offset..offset + data.len()].copy_from_slice(data);
        }
        assert_eq!(restored, after);
        assert_eq!(snapshot.identity_hex().len(), 2 * IDENTITY_BYTES);
        assert!(snapshot.identity_hex().starts_with(&format!("{:02x}", digest(&bytes[IDENTITY_BYTES..])[0])));
    }

    #[test]
    fn a_snapshot_with_a_run_outside_its_memory_or_out_of_order_is_refused() {
        let with_identity = |body: Vec<u8>| [vec![0; IDENTITY_BYTES], body].concat();
        let mut outside = 8_u32.to_le_bytes().to_vec();
        outside.extend_from_slice(&6_u32.to_le_bytes());
        outside.extend_from_slice(&4_u32.to_le_bytes());
        outside.extend_from_slice(&[1, 2, 3, 4]);
        assert!(decode(&with_identity(outside)).is_none());
        let mut backwards = 16_u32.to_le_bytes().to_vec();
        for offset in [8_u32, 0] {
            backwards.extend_from_slice(&offset.to_le_bytes());
            backwards.extend_from_slice(&1_u32.to_le_bytes());
            backwards.push(1);
        }
        assert!(decode(&with_identity(backwards)).is_none());
        let mut cut = 16_u32.to_le_bytes().to_vec();
        cut.extend_from_slice(&0_u32.to_le_bytes());
        cut.extend_from_slice(&4_u32.to_le_bytes());
        cut.push(1);
        assert!(decode(&with_identity(cut)).is_none());
        assert!(decode(&[0; IDENTITY_BYTES]).is_none(), "no memory size");
    }
}
