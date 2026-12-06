//! A shared image: memory the broker makes once, seals, and gives a helper
//! at its start, which the helper maps copy-on-write and cannot change
//! (TODO-7704's copy-on-write image, `sandboxing.md` section 17.5). The
//! script hosts share the snapshot after the prelude this way, so that the
//! pages no script host writes are held once for all of them rather than
//! once in each.
//!
//! Linux alone: a memory file (`memfd_create(2)`) with every seal, handed
//! over as a descriptor the helper is started with, named with the
//! image's identity in [`SHARED_IMAGE_VARIABLE`]. Elsewhere none is made,
//! and a helper copies what it needs.

use std::io;

/// The variable that tells a helper the descriptor of its shared image and
/// the image's identity, as `<descriptor>:<identity>`.
pub const SHARED_IMAGE_VARIABLE: &str = "NEOTELETEXT_SHARED_IMAGE";

/// The longest identity an image may have: a SHA-256 in hexadecimal.
const MAX_IDENTITY_BYTES: usize = 64;

/// A sealed image, made by the broker or given to this process.
#[derive(Debug)]
pub struct SharedImage {
    #[cfg(target_os = "linux")]
    inner: crate::linux::image::Image,
    /// What the image holds, as its maker named it: a helper refuses an
    /// image whose identity is not the one it expects, such as one made
    /// from another build's snapshot.
    identity: String,
}

/// Whether `identity` may name an image: letters and digits, at most
/// [`MAX_IDENTITY_BYTES`], so that it passes through a variable whole.
fn valid_identity(identity: &str) -> bool {
    !identity.is_empty() && identity.len() <= MAX_IDENTITY_BYTES && identity.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

impl SharedImage {
    /// A new image of `length` bytes, zeros but for `runs` (each an offset
    /// and its bytes), sealed against every change, named `identity`.
    ///
    /// # Errors
    /// When the image cannot be made or sealed, a run lies outside it, the
    /// identity is not letters and digits, or this is not Linux.
    pub fn make<'a>(identity: &str, length: usize, runs: impl IntoIterator<Item = (usize, &'a [u8])>) -> io::Result<Self> {
        if !valid_identity(identity) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "an image's identity is letters and digits"));
        }
        #[cfg(target_os = "linux")]
        {
            Ok(Self { inner: crate::linux::image::Image::make(length, runs)?, identity: identity.to_owned() })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (length, runs.into_iter());
            Err(io::Error::new(io::ErrorKind::Unsupported, "a shared image is made on Linux alone"))
        }
    }

    /// The image this process was started with, if it was given one: none
    /// when it was not; an error when the one given is not a sealed image,
    /// or not the image `identity` names.
    #[must_use]
    pub fn inherited(identity: &str) -> Option<io::Result<Self>> {
        let given = std::env::var(SHARED_IMAGE_VARIABLE).ok()?;
        Some(Self::from_variable(&given, identity))
    }

    /// The image `given` (the variable's value) names, if it is `identity`.
    #[cfg_attr(not(target_os = "linux"), allow(clippy::unnecessary_wraps, reason = "Linux's can fail"))]
    fn from_variable(given: &str, identity: &str) -> io::Result<Self> {
        let refused = |why: &str| io::Error::new(io::ErrorKind::InvalidData, format!("the shared image given is refused: {why}"));
        let (number, named) = given.split_once(':').ok_or_else(|| refused("the variable is not a descriptor and an identity"))?;
        let number: i32 = number.parse().map_err(|_| refused("no descriptor"))?;
        #[cfg(target_os = "linux")]
        {
            // Taken before it is judged, so that a refused one is closed.
            let image = crate::linux::image::Image::inherited(crate::unix::take_inherited(number)?)?;
            if named != identity {
                return Err(refused("it holds another build's image"));
            }
            Ok(Self { inner: image, identity: named.to_owned() })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (number, named, identity);
            Err(refused("a shared image is given on Linux alone"))
        }
    }

    /// Its identity, as its maker named it.
    #[must_use]
    pub fn identity(&self) -> &str {
        &self.identity
    }

    /// Its length in bytes.
    #[must_use]
    pub fn length(&self) -> usize {
        #[cfg(target_os = "linux")]
        {
            self.inner.length()
        }
        #[cfg(not(target_os = "linux"))]
        0
    }

    /// Maps the image privately over `region`, which must start on a page
    /// and be exactly the image's length, a whole number of pages:
    /// afterwards `region` holds the image's bytes, as if they had been
    /// copied in, but its pages are the image's own, shared with every
    /// process that mapped it, until this process writes one. The image
    /// never changes.
    ///
    /// # Errors
    /// When `region` is not the image's whole pages or the mapping fails:
    /// `region` then holds either what it held or zeros.
    pub fn overlay(&self, region: &mut [u8]) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            self.inner.overlay(region)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = region;
            Err(io::Error::new(io::ErrorKind::Unsupported, "a shared image is mapped on Linux alone"))
        }
    }

    /// The descriptor a helper is started holding, and the variable's
    /// value that names it.
    #[cfg(target_os = "linux")]
    pub(crate) fn given(&self) -> (std::os::fd::RawFd, String) {
        let number = self.inner.raw();
        (number, format!("{number}:{}", self.identity))
    }
}

#[cfg(test)]
mod tests {
    use super::valid_identity;

    #[test]
    fn an_identity_is_letters_and_digits_and_short() {
        assert!(valid_identity("0123abcdef"));
        assert!(!valid_identity(""));
        assert!(!valid_identity("a:b"));
        assert!(!valid_identity(&"a".repeat(65)));
    }
}
