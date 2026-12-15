//! Decoding a WAV or FLAC stream into its channels, at the file's own rate
//! and, for a 16-bit or 8-bit file, as 16-bit integers (see [`store`]).
//!
//! The decoders write each sample straight into its channel, so a load holds
//! no interleaved copy and no buffer that grew past what the audio needs.
//! Control thread only, like everything in [`super`].

use std::fmt::Display;
use std::io::Read;

use super::store::{self, Channels, Frames};

/// A decoded file at its own rate: its first channel and, for a file of two
/// or more channels, its second. Further channels are not kept, and a mono
/// file is held once.
pub(super) struct Decoded {
    pub(super) sample_rate: u32,
    pub(super) frames: Frames,
}

/// Audio container formats the loaders can decode.
enum AudioFormat {
    Wav,
    Flac,
}

/// Decodes `reader`, choosing the format by the header's magic bytes, with
/// `source`'s extension as a fallback. `size` is the input's length in bytes
/// when known, which lets a header's length be checked before it is reserved.
pub(super) fn decode(
    source: &str,
    mut reader: Box<dyn Read>,
    size: Option<u64>,
) -> Result<Decoded, String> {
    // Peek the header magic so format detection is header-driven (authoritative)
    // with the file extension as a fallback. The source readers (file or HTTPS
    // stream) are not seekable, so the consumed bytes are chained back on.
    let mut magic = [0u8; 4];
    let filled = read_magic(&mut reader, &mut magic)?;
    let format = detect_format(source, &magic[..filled])?;
    let reader = std::io::Cursor::new(magic[..filled].to_vec()).chain(reader);
    let decoded = match format {
        AudioFormat::Wav => decode_wav(reader, size)?,
        AudioFormat::Flac => decode_flac(reader, size)?,
    };
    // Reads convert from the file's rate, so a file must have one.
    if decoded.sample_rate == 0 {
        return Err("sample has a sample rate of 0".to_string());
    }
    Ok(decoded)
}

/// Frames a full channel grows by at least: one not reserved up front, or
/// one whose header understated its length. A file that claims more than it
/// holds costs at most this, or twice what it did hold.
const FIRST_RESERVATION: usize = 1 << 20;

/// How many times its own size a FLAC stream may claim to decode to and
/// still have that length reserved up front. Real recordings compress to
/// about half; a stream claiming more (long silence, or a false header)
/// grows as it decodes instead.
const FLAC_MAX_EXPANSION: u64 = 8;

/// The frames to reserve per channel before decoding: the header's `frames`
/// when `channels` of `bytes_per_sample` each fit in `expansion` times the
/// input's `size`, otherwise none. A reservation made up front is never
/// moved, which keeps a long stereo file from being copied as its two
/// channels take turns growing.
fn reservation(
    frames: usize,
    channels: usize,
    bytes_per_sample: u64,
    size: Option<u64>,
    expansion: u64,
) -> usize {
    let claimed = (frames as u64)
        .saturating_mul(channels as u64)
        .saturating_mul(bytes_per_sample);
    match size {
        Some(size) if claimed <= size.saturating_mul(expansion) => frames,
        _ => 0,
    }
}

/// Splits `samples`, interleaved over `channels`, into the first two
/// channels, each reserved at `reserved` frames before any is read. A full
/// channel grows toward the `frames` the header gives, in steps no larger
/// than what has been read, so a truthful header ends with no slack. A
/// trailing partial frame without a second sample reads its first on both
/// sides, as a mono frame does.
pub(super) fn split<T: Copy, E: Display>(
    samples: impl Iterator<Item = Result<T, E>>,
    channels: usize,
    frames: usize,
    reserved: usize,
) -> Result<(Vec<T>, Option<Vec<T>>), String> {
    let channels = channels.max(1);
    let mut left = Vec::new();
    let mut right = (channels > 1).then(Vec::new);
    for channel in std::iter::once(&mut left).chain(right.as_mut()) {
        // A length that cannot be reserved at once may still be more than
        // arrives: grow toward it instead, refusing only what does arrive.
        let _ = channel.try_reserve_exact(reserved);
    }
    let mut channel = 0;
    for sample in samples {
        let sample = sample.map_err(|err| err.to_string())?;
        match (channel, &mut right) {
            (0, _) => push(&mut left, sample, frames)?,
            (1, Some(right)) => push(right, sample, frames)?,
            _ => {}
        }
        channel = (channel + 1) % channels;
    }
    if let Some(right) = &mut right {
        if let (true, Some(&last)) = (right.len() < left.len(), left.last()) {
            push(right, last, frames)?;
        }
    }
    // A header that gave too few frames left a channel grown past its
    // length: give the slack back.
    left.shrink_to_fit();
    if let Some(right) = &mut right {
        right.shrink_to_fit();
    }
    Ok((left, right))
}

/// Pushes `sample`, growing a full `channel` toward `frames`: by what it
/// holds (at least [`FIRST_RESERVATION`]) up to `frames`, and past `frames`
/// the same way. Refuses a length that cannot be held rather than aborting
/// on the allocation.
fn push<T>(channel: &mut Vec<T>, sample: T, frames: usize) -> Result<(), String> {
    if channel.len() == channel.capacity() {
        let len = channel.len();
        let step = len.max(FIRST_RESERVATION);
        let more = if len < frames {
            step.min(frames - len)
        } else {
            step
        };
        channel
            .try_reserve_exact(more)
            .map_err(|_| format!("sample of {} frames is too large to hold", len + more))?;
    }
    channel.push(sample);
    Ok(())
}

/// Reads up to `buf.len()` header bytes, returning how many were read. Short
/// reads are tolerated so detection can fall back to the file extension.
fn read_magic<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<usize, String> {
    let mut filled = 0;
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(err) => return Err(format!("Failed to read audio header: {}", err)),
        }
    }
    Ok(filled)
}

fn detect_format(source: &str, magic: &[u8]) -> Result<AudioFormat, String> {
    if magic.starts_with(b"RIFF") {
        return Ok(AudioFormat::Wav);
    }
    if magic.starts_with(b"fLaC") {
        return Ok(AudioFormat::Flac);
    }

    match source_extension(source).as_deref() {
        Some("wav") => Ok(AudioFormat::Wav),
        Some("flac") => Ok(AudioFormat::Flac),
        _ => Err(format!(
            "Unsupported audio format for '{}': expected WAV or FLAC",
            source
        )),
    }
}

/// Lowercased file extension of `source`, ignoring any URL query/fragment.
fn source_extension(source: &str) -> Option<String> {
    let path = source.split(['?', '#']).next().unwrap_or(source);
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let (_, ext) = name.rsplit_once('.')?;
    if ext.is_empty() {
        None
    } else {
        Some(ext.to_ascii_lowercase())
    }
}

/// Decodes a WAV stream, scaling integer samples to `-1.0..=1.0`.
fn decode_wav<R: Read>(reader: R, size: Option<u64>) -> Result<Decoded, String> {
    let mut wav =
        hound::WavReader::new(reader).map_err(|err| format!("Failed to decode WAV: {}", err))?;
    let spec = wav.spec();
    let channels = spec.channels.max(1) as usize;
    let frames = (wav.len() as usize).div_ceil(channels);
    let bytes_per_sample = u64::from(spec.bits_per_sample).div_ceil(8);
    let reserved = reservation(frames, channels, bytes_per_sample, size, 1);
    let frames = match spec.sample_format {
        hound::SampleFormat::Float => {
            float_frames(split(wav.samples::<f32>(), channels, frames, reserved)?)
        }
        hound::SampleFormat::Int => int_frames(
            wav.samples::<i32>(),
            spec.bits_per_sample.into(),
            channels,
            frames,
            reserved,
        )?,
    };
    Ok(Decoded {
        sample_rate: spec.sample_rate,
        frames,
    })
}

/// Decodes a FLAC stream, matching the normalization used for integer WAV so
/// both formats share the downstream contract. A stream whose header gives
/// its length must decode to exactly that many frames: one that ends early
/// at a frame boundary decodes without an error otherwise, and would play
/// cut short, and one that runs on is refused at its first extra sample,
/// before a channel grows past the header's length.
fn decode_flac<R: Read>(reader: R, size: Option<u64>) -> Result<Decoded, String> {
    let fail = |err: &dyn Display| format!("Failed to decode FLAC: {}", err);
    let mut flac = claxon::FlacReader::new(reader).map_err(|err| fail(&err))?;
    let info = flac.streaminfo();
    let channels = info.channels.max(1) as usize;
    // The stream's length is optional in its header; unknown, the channels
    // grow and are trimmed after.
    let claimed = info.samples;
    let frames = match claimed.map(usize::try_from) {
        Some(Ok(frames)) => frames,
        Some(Err(_)) => {
            return Err(fail(&format_args!(
                "its header says {} frames, more than can be held",
                info.samples.unwrap_or_default()
            )))
        }
        None => 0,
    };
    let bytes_per_sample = u64::from(info.bits_per_sample).div_ceil(8);
    let reserved = reservation(frames, channels, bytes_per_sample, size, FLAC_MAX_EXPANSION);
    // Samples past the header's length: an error before the channels take it.
    let most = claimed.map(|frames| frames.saturating_mul(channels as u64));
    let mut read = 0u64;
    let samples = flac.samples().map(|sample| {
        read += 1;
        match (sample, most) {
            (Err(err), _) => Err(err.to_string()),
            (Ok(_), Some(most)) if read > most => Err(format!(
                "the stream holds more than the {} frames its header says",
                most / channels as u64
            )),
            (Ok(value), _) => Ok(value),
        }
    });
    let frames = int_frames(samples, info.bits_per_sample, channels, frames, reserved)
        .map_err(|err| fail(&err))?;
    if let Some(claimed) = claimed.filter(|&claimed| claimed != frames.len() as u64) {
        return Err(fail(&format_args!(
            "the stream holds {} frames, but its header says {}",
            frames.len(),
            claimed
        )));
    }
    Ok(Decoded {
        sample_rate: info.sample_rate,
        frames,
    })
}

/// Splits integer samples `bits` deep into frames: held as 16-bit
/// integers when [`store::holds_as_i16`], otherwise scaled to `-1.0..=1.0`.
fn int_frames<E: Display>(
    samples: impl Iterator<Item = Result<i32, E>>,
    bits: u32,
    channels: usize,
    frames: usize,
    reserved: usize,
) -> Result<Frames, String> {
    if store::holds_as_i16(bits) {
        let samples = samples.map(|sample| sample.map(|value| store::to_i16(value, bits)));
        let (left, right) = split(samples, channels, frames, reserved)?;
        return Ok(Frames::I16(Channels::new(left, right)));
    }
    let scale = int_scale(bits);
    let samples = samples.map(|sample| sample.map(|value| (value as f32 / scale).clamp(-1.0, 1.0)));
    Ok(float_frames(split(samples, channels, frames, reserved)?))
}

/// Float channels as held.
pub(super) fn float_frames((left, right): (Vec<f32>, Option<Vec<f32>>)) -> Frames {
    Frames::F32(Channels::new(left, right))
}

/// The divisor that maps a `bits`-deep integer sample to `-1.0..=1.0`.
fn int_scale(bits: u32) -> f32 {
    (1_i64 << bits.saturating_sub(1)) as f32
}

#[cfg(test)]
#[path = "decode_tests.rs"]
mod tests;
