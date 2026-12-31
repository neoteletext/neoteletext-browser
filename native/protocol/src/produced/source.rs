//! What a made message's fields are drawn from: bytes, from a fuzzer or a
//! seeded generator, read a few at a time. When the bytes run out every
//! draw is zero, so any input makes a message.
//!
//! A draw of a count or a bounded number is biased to its edges: zero, one,
//! its bound and one less than its bound come far more often than an even
//! draw would give them, since a bound is where a producer and a receiver
//! most often disagree.

/// Bytes to draw a message's fields from.
#[derive(Debug)]
pub struct Source<'a> {
    bytes: &'a [u8],
}

/// How a bounded draw is taken, from its first byte: one of the edges, or
/// an even draw.
const EDGES: u8 = 4;
/// Of the 256 values of that byte, those below this take an edge.
const EDGE_SHARE: u8 = 96;

impl<'a> Source<'a> {
    /// Draws from `bytes`.
    #[must_use]
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    /// Whether every byte has been drawn.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// The next byte, or zero.
    pub fn u8(&mut self) -> u8 {
        match self.bytes.split_first() {
            Some((first, rest)) => {
                self.bytes = rest;
                *first
            }
            None => 0,
        }
    }

    /// Two bytes, big-endian.
    pub fn u16(&mut self) -> u16 {
        u16::from_be_bytes([self.u8(), self.u8()])
    }

    /// Four bytes, big-endian.
    pub fn u32(&mut self) -> u32 {
        u32::from_be_bytes([self.u8(), self.u8(), self.u8(), self.u8()])
    }

    /// Eight bytes, big-endian.
    pub fn u64(&mut self) -> u64 {
        let [a, b, c, d] = self.u32().to_be_bytes();
        let [e, f, g, h] = self.u32().to_be_bytes();
        u64::from_be_bytes([a, b, c, d, e, f, g, h])
    }

    /// One byte as a signed number.
    pub fn i8(&mut self) -> i8 {
        i8::from_be_bytes([self.u8()])
    }

    /// Two bytes as a signed number.
    pub fn i16(&mut self) -> i16 {
        i16::from_be_bytes(self.u16().to_be_bytes())
    }

    /// Four bytes as a signed number.
    pub fn i32(&mut self) -> i32 {
        i32::from_be_bytes(self.u32().to_be_bytes())
    }

    /// Eight bytes as a signed number.
    pub fn i64(&mut self) -> i64 {
        i64::from_be_bytes(self.u64().to_be_bytes())
    }

    /// A flag.
    pub fn bool(&mut self) -> bool {
        self.u8() & 1 == 1
    }

    /// A number from 0 to `most`, both included, biased to the edges.
    pub fn up_to(&mut self, most: u64) -> u64 {
        let how = self.u8();
        if how < EDGE_SHARE {
            return match how % EDGES {
                0 => 0,
                1 => most.min(1),
                2 => most.saturating_sub(1),
                _ => most,
            };
        }
        match most.checked_add(1) {
            Some(span) => self.u64().checked_rem(span).unwrap_or(0),
            None => self.u64(),
        }
    }

    /// A number from `least` to `most`, both included, biased to the
    /// edges; `least` when `most` is below it.
    pub fn within(&mut self, least: u64, most: u64) -> u64 {
        least.saturating_add(self.up_to(most.saturating_sub(least)))
    }

    /// A signed number from `least` to `most`, both included, biased to
    /// the edges; `least` when `most` is below it.
    pub fn within_signed(&mut self, least: i64, most: i64) -> i64 {
        let span = u64::try_from(i128::from(most).saturating_sub(i128::from(least)).max(0)).unwrap_or(u64::MAX);
        let offset = i128::from(self.up_to(span));
        i64::try_from(i128::from(least).saturating_add(offset)).unwrap_or(least)
    }

    /// A count from 0 to `most`, both included, biased to the edges.
    pub fn count(&mut self, most: usize) -> usize {
        usize::try_from(self.up_to(u64::try_from(most).unwrap_or(u64::MAX))).unwrap_or(most)
    }

    /// An index below `length`, evenly; 0 for an empty range.
    pub fn below(&mut self, length: usize) -> usize {
        let length = u64::try_from(length).unwrap_or(u64::MAX);
        if length == 0 {
            return 0;
        }
        usize::try_from(u64::from(self.u32()).checked_rem(length).unwrap_or(0)).unwrap_or(0)
    }

    /// One of `choices`, or none when there are none.
    pub fn pick<T: Copy>(&mut self, choices: &[T]) -> Option<T> {
        let at = self.below(choices.len());
        choices.get(at).copied()
    }

    /// Up to `most` items, each made by `make`.
    pub fn list<T>(&mut self, most: usize, mut make: impl FnMut(&mut Self) -> T) -> Vec<T> {
        let count = self.count(most);
        (0..count).map(|_| make(self)).collect()
    }

    /// Exactly `length` bytes.
    pub fn exactly(&mut self, length: usize) -> Vec<u8> {
        (0..length).map(|_| self.u8()).collect()
    }

    /// Up to `most` bytes, any values.
    pub fn bytes(&mut self, most: usize) -> Vec<u8> {
        let count = self.count(most);
        self.exactly(count)
    }

    /// Up to `most` bytes of visible ASCII (0x21 to 0x7E): what an address
    /// or a name is made of.
    pub fn graphic(&mut self, most: usize) -> String {
        const FIRST: u8 = 0x21;
        const SPAN: u8 = 0x7E - 0x21 + 1;
        let count = self.count(most);
        (0..count).map(|_| char::from(FIRST.saturating_add(self.u8() % SPAN))).collect()
    }

    /// Up to `most` bytes of plain text: characters that are no control
    /// character, of one to four bytes in UTF-8, cut at a character's
    /// boundary.
    pub fn plain(&mut self, most: usize) -> String {
        let room = self.count(most);
        let mut text = String::new();
        loop {
            let drawn = self.u32().checked_rem(u32::from(char::MAX).saturating_add(1)).unwrap_or(0);
            let character = char::from_u32(drawn).filter(|character| !character.is_control()).unwrap_or('a');
            if text.len().saturating_add(character.len_utf8()) > room || self.is_empty() {
                return text;
            }
            text.push(character);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty source draws zeros, and a bounded draw stays in its bounds.
    #[test]
    fn draws_stay_in_their_bounds() {
        let mut empty = Source::new(&[]);
        assert_eq!((empty.u32(), empty.count(9), empty.within(3, 7)), (0, 0, 3));
        let bytes: Vec<u8> = (0..=255).cycle().take(4096).collect();
        let mut source = Source::new(&bytes);
        while !source.is_empty() {
            assert!(source.up_to(10) <= 10);
            assert!((5..=9).contains(&source.within(5, 9)));
            assert!((-3..=4).contains(&source.within_signed(-3, 4)));
            assert!(source.plain(7).len() <= 7);
            assert!(source.graphic(5).bytes().all(|byte| byte.is_ascii_graphic()));
        }
    }
}
