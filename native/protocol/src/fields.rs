//! The fields of a payload: the strict reader every message is parsed
//! with, which fails on any short read and refuses what runs on, and the
//! writers of the fields every pipe shares (a page key, cleaned text, a
//! list of keys).

use interface_core::canvas::PageKey;

use crate::text::{clean, is_clean};
use crate::{MAX_PAGES, ProtocolError};

pub(crate) const KEY_BYTES: usize = 6;

/// Reads fields from a payload, failing on any short read.
pub(crate) struct Fields<'a> {
    bytes: &'a [u8],
}

impl<'a> Fields<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes }
    }

    pub(crate) fn take(&mut self, count: usize) -> Result<&'a [u8], ProtocolError> {
        if self.bytes.len() < count {
            return Err(ProtocolError::BadValue("payload ends early"));
        }
        let (taken, rest) = self.bytes.split_at(count);
        self.bytes = rest;
        Ok(taken)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// How many bytes are left to read.
    pub(crate) fn remaining(&self) -> usize {
        self.bytes.len()
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N], ProtocolError> {
        self.take(N)?.try_into().map_err(|_| ProtocolError::BadValue("payload ends early"))
    }

    pub(crate) fn u8(&mut self) -> Result<u8, ProtocolError> {
        Ok(u8::from_be_bytes(self.array()?))
    }

    pub(crate) fn u16(&mut self) -> Result<u16, ProtocolError> {
        Ok(u16::from_be_bytes(self.array()?))
    }

    pub(crate) fn u32(&mut self) -> Result<u32, ProtocolError> {
        Ok(u32::from_be_bytes(self.array()?))
    }

    pub(crate) fn u64(&mut self) -> Result<u64, ProtocolError> {
        Ok(u64::from_be_bytes(self.array()?))
    }

    pub(crate) fn i8(&mut self) -> Result<i8, ProtocolError> {
        Ok(i8::from_be_bytes(self.array()?))
    }

    pub(crate) fn i16(&mut self) -> Result<i16, ProtocolError> {
        Ok(i16::from_be_bytes(self.array()?))
    }

    pub(crate) fn i32(&mut self) -> Result<i32, ProtocolError> {
        Ok(i32::from_be_bytes(self.array()?))
    }

    /// Every byte that is left.
    pub(crate) fn rest(&mut self) -> &'a [u8] {
        core::mem::take(&mut self.bytes)
    }

    /// Bytes after their four-byte length, which is at most `max`; `what`
    /// names the field refused. The length is held to `max` before a byte
    /// is taken, and nothing is copied.
    pub(crate) fn bytes(&mut self, max: usize, what: &'static str) -> Result<&'a [u8], ProtocolError> {
        let length = usize::try_from(self.u32()?).map_err(|_| ProtocolError::BadValue(what))?;
        if length > max {
            return Err(ProtocolError::BadValue(what));
        }
        self.take(length)
    }

    /// UTF-8 after its four-byte length of at most `max` bytes, as it
    /// came: its reader says what else it must be.
    pub(crate) fn string(&mut self, max: usize, what: &'static str) -> Result<String, ProtocolError> {
        core::str::from_utf8(self.bytes(max, what)?).map(str::to_owned).map_err(|_| ProtocolError::BadValue(what))
    }

    /// A page of a channel: its number a display page, as
    /// [`Fields::display_page`], since a decoder refuses any other and
    /// would restart for it (finding F-29).
    pub(crate) fn key(&mut self) -> Result<PageKey, ProtocolError> {
        let channel = self.u32()?;
        let page = self.channel_page()?;
        Ok(PageKey { channel, page })
    }

    pub(crate) fn keys(&mut self) -> Result<Vec<PageKey>, ProtocolError> {
        let count = self.count_u16(MAX_PAGES, "too many pages")?;
        (0..count).map(|_| self.key()).collect()
    }

    /// A page a channel may have, hexadecimal digits included
    /// ([`interface_core::channel::is_channel_page`]).
    pub(crate) fn channel_page(&mut self) -> Result<u16, ProtocolError> {
        let page = self.u16()?;
        check_page(page)?;
        Ok(page)
    }

    /// A page a viewer can key, 100 to 899 with decimal digits: a typed
    /// number, never a page with a hexadecimal digit (TR 100 287 clause
    /// 10.1, REQ-313). Only links carry one.
    #[cfg(feature = "links")]
    pub(crate) fn keyable_page(&mut self) -> Result<u16, ProtocolError> {
        let page = self.u16()?;
        interface_core::channel::page_index(page).ok_or(ProtocolError::BadValue("page number"))?;
        Ok(page)
    }

    /// A one-byte flag: 0 or 1, nothing else; `reason` names what was
    /// neither.
    pub(crate) fn flag(&mut self, reason: &'static str) -> Result<bool, ProtocolError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(ProtocolError::BadValue(reason)),
        }
    }

    /// A one-byte count of at most `max`.
    pub(crate) fn count_u8(&mut self, max: usize, reason: &'static str) -> Result<usize, ProtocolError> {
        let count = usize::from(self.u8()?);
        if count > max { Err(ProtocolError::BadValue(reason)) } else { Ok(count) }
    }

    /// A two-byte count of at most `max`.
    pub(crate) fn count_u16(&mut self, max: usize, reason: &'static str) -> Result<usize, ProtocolError> {
        let count = usize::from(self.u16()?);
        if count > max { Err(ProtocolError::BadValue(reason)) } else { Ok(count) }
    }

    /// A two-byte count of things none of which takes fewer than
    /// `least_bytes` of what follows: a count the bytes left could not
    /// hold is refused before anything is made room for, so that a
    /// section is bounded by its bytes alone and a short one cannot ask
    /// for the room of 65,535 things.
    pub(crate) fn count_within(&mut self, least_bytes: usize, reason: &'static str) -> Result<usize, ProtocolError> {
        let count = usize::from(self.u16()?);
        if count.saturating_mul(least_bytes) > self.remaining() { Err(ProtocolError::BadValue(reason)) } else { Ok(count) }
    }

    pub(crate) fn text(&mut self, max_bytes: usize) -> Result<String, ProtocolError> {
        let length = usize::from(self.u16()?);
        if length > max_bytes {
            return Err(ProtocolError::BadValue("text too long"));
        }
        let text = std::str::from_utf8(self.take(length)?).map_err(|_| ProtocolError::BadValue("text not UTF-8"))?;
        if !is_clean(text, max_bytes) {
            return Err(ProtocolError::BadValue("text not cleaned"));
        }
        // A run of combining marks longer than any script writes is cut,
        // not refused (finding F-36's receiving half, TODO-1278 item 5):
        // a sender that did not cut it, as the interface sending what the
        // user typed may not, is not a broken protocol, and what arrives is
        // bounded all the same. `clean` changes nothing else of a text
        // `is_clean` passed.
        Ok(clean(text, max_bytes))
    }

    pub(crate) fn end(&self) -> Result<(), ProtocolError> {
        if self.bytes.is_empty() { Ok(()) } else { Err(ProtocolError::BadValue("payload longer than its fields")) }
    }
}

/// Bytes after their four-byte length.
pub(crate) fn push_bytes(payload: &mut Vec<u8>, bytes: &[u8]) -> Result<(), ProtocolError> {
    payload.extend_from_slice(&u32::try_from(bytes.len()).map_err(|_| ProtocolError::BadValue("length"))?.to_be_bytes());
    payload.extend_from_slice(bytes);
    Ok(())
}

pub(crate) fn push_key(payload: &mut Vec<u8>, key: PageKey) {
    payload.extend_from_slice(&key.channel.to_be_bytes());
    payload.extend_from_slice(&key.page.to_be_bytes());
}

pub(crate) fn push_text(payload: &mut Vec<u8>, text: &str, max_bytes: usize) -> Result<(), ProtocolError> {
    if !is_clean(text, max_bytes) {
        return Err(ProtocolError::BadValue("text not cleaned"));
    }
    let length = u16::try_from(text.len()).map_err(|_| ProtocolError::BadValue("text length"))?;
    payload.extend_from_slice(&length.to_be_bytes());
    payload.extend_from_slice(text.as_bytes());
    Ok(())
}

pub(crate) fn push_keys(payload: &mut Vec<u8>, keys: &[PageKey]) -> Result<(), ProtocolError> {
    push_count(payload, keys.len(), MAX_PAGES, "too many pages")?;
    for &key in keys {
        push_key(payload, key);
    }
    Ok(())
}

/// A one-byte flag.
pub(crate) fn push_flag(payload: &mut Vec<u8>, flag: bool) {
    payload.push(u8::from(flag));
}

/// A two-byte count of at most `max`.
pub(crate) fn push_count(payload: &mut Vec<u8>, count: usize, max: usize, reason: &'static str) -> Result<(), ProtocolError> {
    if count > max {
        return Err(ProtocolError::BadValue(reason));
    }
    payload.extend_from_slice(&u16::try_from(count).map_err(|_| ProtocolError::BadValue(reason))?.to_be_bytes());
    Ok(())
}

/// A one-byte count of at most `max`.
pub(crate) fn push_count_u8(payload: &mut Vec<u8>, count: usize, max: usize, reason: &'static str) -> Result<(), ProtocolError> {
    if count > max {
        return Err(ProtocolError::BadValue(reason));
    }
    payload.push(u8::try_from(count).map_err(|_| ProtocolError::BadValue(reason))?);
    Ok(())
}

/// Refuses a number that is no page a channel may have: what every
/// message naming a page shown, fetched or drawn is held to.
///
/// # Errors
/// [`ProtocolError::BadValue`] for any other number.
pub(crate) fn check_page(page: u16) -> Result<(), ProtocolError> {
    if interface_core::channel::is_channel_page(page) { Ok(()) } else { Err(ProtocolError::BadValue("page number")) }
}
