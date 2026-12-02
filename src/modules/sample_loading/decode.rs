//! Decoding a WAV or FLAC stream into its channels, at the file's own rate.
//!
//! The decoders write each sample straight into its channel, reserved once
//! at the length the file's header gives, so a load holds no interleaved
//! copy and no buffer that grew past what the audio needs. Control thread
//! only, like everything in [`super`].

use std::fmt::Display;
use std::io::Read;

/// A decoded file at its own rate: its first channel and, for a file of two
/// or more channels, its second. Further channels are not kept.
pub(super) struct Decoded {
    pub(super) sample_rate: u32,
    pub(super) left: Vec<f32>,
    pub(super) right: Option<Vec<f32>>,
}

/// Audio container formats the loaders can decode.
enum AudioFormat {
    Wav,
    Flac,
}

/// Decodes `reader`, choosing the format by the header's magic bytes, with
/// `source`'s extension as a fallback.
pub(super) fn decode(source: &str, mut reader: Box<dyn Read>) -> Result<Decoded, String> {
    // Peek the header magic so format detection is header-driven (authoritative)
    // with the file extension as a fallback. The source readers (file or HTTPS
    // stream) are not seekable, so the consumed bytes are chained back on.
    let mut magic = [0u8; 4];
    let filled = read_magic(&mut reader, &mut magic)?;
    let format = detect_format(source, &magic[..filled])?;
    let reader = std::io::Cursor::new(magic[..filled].to_vec()).chain(reader);
    match format {
        AudioFormat::Wav => decode_wav(reader),
        AudioFormat::Flac => decode_flac(reader),
    }
}

/// Frames reserved per channel before any sample is read: a header's length
/// is a claim until the samples arrive, so a file that claims more than it
/// holds costs at most this, or twice what it did hold.
const FIRST_RESERVATION: usize = 1 << 20;

/// Splits `samples`, interleaved over `channels`, into the first two
/// channels. A channel is reserved toward the `frames` the header gives, in
/// steps no larger than what has been read, so a truthful header ends with
/// no slack. A trailing partial frame without a second sample reads its
/// first on both sides, as a mono frame does.
pub(super) fn split<E: Display>(
    samples: impl Iterator<Item = Result<f32, E>>,
    channels: usize,
    frames: usize,
) -> Result<(Vec<f32>, Option<Vec<f32>>), String> {
    let channels = channels.max(1);
    let mut left = Vec::new();
    let mut right = (channels > 1).then(Vec::new);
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
fn decode_wav<R: Read>(reader: R) -> Result<Decoded, String> {
    let mut wav =
        hound::WavReader::new(reader).map_err(|err| format!("Failed to decode WAV: {}", err))?;
    let spec = wav.spec();
    let channels = spec.channels.max(1) as usize;
    let frames = (wav.len() as usize).div_ceil(channels);
    let (left, right) = match spec.sample_format {
        hound::SampleFormat::Float => split(wav.samples::<f32>(), channels, frames)?,
        hound::SampleFormat::Int => {
            let scale = int_scale(u32::from(spec.bits_per_sample));
            let samples = wav
                .samples::<i32>()
                .map(|sample| sample.map(|value| (value as f32 / scale).clamp(-1.0, 1.0)));
            split(samples, channels, frames)?
        }
    };
    Ok(Decoded {
        sample_rate: spec.sample_rate,
        left,
        right,
    })
}

/// Decodes a FLAC stream, matching the normalization used for integer WAV so
/// both formats share the downstream contract.
#[cfg(not(target_arch = "wasm32"))]
fn decode_flac<R: Read>(reader: R) -> Result<Decoded, String> {
    let mut flac =
        claxon::FlacReader::new(reader).map_err(|err| format!("Failed to decode FLAC: {}", err))?;
    let info = flac.streaminfo();
    let channels = info.channels.max(1) as usize;
    // The stream's length is optional in its header; unknown, the channels
    // grow and are trimmed after.
    let frames = info
        .samples
        .and_then(|frames| usize::try_from(frames).ok())
        .unwrap_or(0);
    let scale = int_scale(info.bits_per_sample);
    let samples = flac
        .samples()
        .map(|sample| sample.map(|value| (value as f32 / scale).clamp(-1.0, 1.0)));
    let (left, right) = split(samples, channels, frames)?;
    Ok(Decoded {
        sample_rate: info.sample_rate,
        left,
        right,
    })
}

#[cfg(target_arch = "wasm32")]
fn decode_flac<R: Read>(_reader: R) -> Result<Decoded, String> {
    Err("FLAC decoding is not available on wasm32".to_string())
}

/// The divisor that maps a `bits`-deep integer sample to `-1.0..=1.0`.
fn int_scale(bits: u32) -> f32 {
    (1_i64 << bits.saturating_sub(1)) as f32
}

#[cfg(test)]
#[path = "decode_tests.rs"]
mod tests;
