//! `render --audio FILE.flac`: a render's sound as FLAC, lossless, by
//! `flacenc` (the owner's approval by name, neoteletext-common's DEC-7891).
//! The sound is encoded a block at a time as it comes, so only the
//! encoded frames are held, and written whole at the end, when the
//! stream's length and its MD5 signature are known (RFC 9639 section
//! 8.2, the STREAMINFO block, which comes first).

use flacenc::bitsink::ByteSink;
use flacenc::component::{BitRepr, Stream};
use flacenc::config::Encoder;
use flacenc::error::{Verified, Verify};
use flacenc::source::{Context, Fill, FrameBuf};

use crate::limits::{BYTES_PER_SAMPLE, SAMPLE_RATE_HZ};

/// The sound's channels: mono, as the runner mixes it.
const CHANNELS: usize = 1;
/// Its bits a sample.
const BITS_PER_SAMPLE: usize = 8 * BYTES_PER_SAMPLE;

/// A FLAC stream being encoded.
pub struct Flac {
    config: Verified<Encoder>,
    stream: Stream,
    framebuf: FrameBuf,
    context: Context,
    /// Samples not yet a whole block.
    pending: Vec<i32>,
    block_size: usize,
}

impl Flac {
    /// A stream with nothing in it, at the encoder's default settings
    /// (its block of 4096 samples, RFC 9639 section 10.1's usual size).
    ///
    /// # Errors
    /// When the encoder refuses its own settings.
    pub fn new() -> Result<Self, String> {
        let fail = |error: &dyn core::fmt::Debug| format!("the FLAC encoder: {error:?}");
        let config = Encoder::default().into_verified().map_err(|(_, error)| fail(&error))?;
        let block_size = config.block_size;
        let rate = usize::try_from(SAMPLE_RATE_HZ).map_err(|error| fail(&error))?;
        let mut stream = Stream::new(rate, CHANNELS, BITS_PER_SAMPLE).map_err(|error| fail(&error))?;
        stream.stream_info_mut().set_block_sizes(block_size, block_size).map_err(|error| fail(&error))?;
        let framebuf = FrameBuf::with_size(CHANNELS, block_size).map_err(|error| fail(&error))?;
        Ok(Self { config, stream, framebuf, context: Context::new(BITS_PER_SAMPLE, CHANNELS), pending: Vec::with_capacity(block_size), block_size })
    }

    /// Encodes one block, whole or the last.
    fn encode(&mut self, block: &[i32]) -> Result<(), String> {
        let fail = |error: &dyn core::fmt::Debug| format!("the FLAC encoder: {error:?}");
        (&mut self.framebuf, &mut self.context).fill_interleaved(block).map_err(|error| fail(&error))?;
        let number = self.context.current_frame_number().ok_or_else(|| fail(&"no frame number"))?;
        let frame = flacenc::encode_fixed_size_frame(&self.config, &self.framebuf, number, self.stream.stream_info()).map_err(|error| fail(&error))?;
        self.stream.add_frame(frame);
        Ok(())
    }

    /// Takes samples, encoding each block as it fills.
    ///
    /// # Errors
    /// When the encoder refuses a block.
    pub fn push(&mut self, samples: &[i16]) -> Result<(), String> {
        for sample in samples {
            self.pending.push(i32::from(*sample));
            if self.pending.len() >= self.block_size {
                let block = core::mem::take(&mut self.pending);
                self.encode(&block)?;
                self.pending = block;
                self.pending.clear();
            }
        }
        Ok(())
    }

    /// The whole file: the last block encoded, the stream's length and its
    /// signature written in its STREAMINFO block.
    ///
    /// # Errors
    /// When the encoder refuses the last block or the file cannot be
    /// written.
    pub fn finish(mut self) -> Result<Vec<u8>, String> {
        if !self.pending.is_empty() {
            let block = core::mem::take(&mut self.pending);
            self.encode(&block)?;
        }
        let digest = self.context.md5_digest();
        let total = self.context.total_samples();
        self.stream.stream_info_mut().set_md5_digest(&digest);
        self.stream.stream_info_mut().set_total_samples(total);
        let mut sink = ByteSink::new();
        self.stream.write(&mut sink).map_err(|error| format!("the FLAC writer: {error:?}"))?;
        Ok(sink.as_slice().to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A FLAC file starts with its marker and STREAMINFO, which says the
    /// rate, the channels, the bits and the samples written (RFC 9639
    /// section 8.2): a second and a bit of a ramp, so that the last block
    /// is a part one.
    #[test]
    fn a_stream_says_its_rate_channels_bits_and_length() {
        let samples: Vec<i16> = (0..50_000_i32).map(|index| i16::try_from(index % 2_000 - 1_000).unwrap()).collect();
        let mut flac = Flac::new().unwrap();
        flac.push(&samples[..12_345]).unwrap();
        flac.push(&samples[12_345..]).unwrap();
        let bytes = flac.finish().unwrap();
        assert_eq!(&bytes[..4], b"fLaC");
        // STREAMINFO's body starts after the marker and a 4-byte block
        // header; the rate (20 bits), channels less one (3), bits less one
        // (5) and total samples (36) start 10 bytes into the body.
        let body = &bytes[8..];
        let packed = u64::from_be_bytes(body[10..18].try_into().unwrap());
        assert_eq!(packed >> 44, u64::from(SAMPLE_RATE_HZ));
        assert_eq!((packed >> 41) & 0b111, 0);
        assert_eq!((packed >> 36) & 0b1_1111, 15);
        assert_eq!(packed & 0xF_FFFF_FFFF, 50_000);
    }
}
